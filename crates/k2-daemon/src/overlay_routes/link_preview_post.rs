//! link-preview-v1 on `POST /cli/thread/post` (`prd-link-previews-v1` §5.1):
//! the optional `linkPreview` param, either a preview object (a person's
//! client fetched it with `/cli/link-preview/fetch`) or `"auto"` (the
//! daemon fetches the first link in the sender's own words now).
//!
//! - An App pass is refused whatever the form (403 `link_preview_refused`).
//! - An agent may only say `"auto"`: an object it wrote is refused (403
//!   `link_preview_auto_only`), so an agent can't put text in a card.
//! - An object is cleaned (§3) and its `url` must be in the sender's own
//!   words (D5), before any reply header is added. Its `image.ref` is
//!   honoured only when this caller's own fetch of that same URL made that
//!   picture; otherwise the post goes without it (`linkPreviewImageDropped`).
//! - `"auto"` never blocks the post: a skipped or failed fetch is reported
//!   as `linkPreviewRefused` and the message goes without a card.
//! - Stored pictures count against the sender's daily byte budget.

use std::collections::HashMap;

use k2_core::overlay::link_preview::{self as lp, LinkPreview};
use serde_json::Value;

use super::{error_json, request_skin, usage};
use crate::session_token::HookPrincipal;

/// The picture door (`GET /cli/thread/link-preview-image`).
#[path = "link_preview_door.rs"]
pub(crate) mod door;
use crate::cli_response::CliResponse;
use crate::link_preview::routes::{self as lp_routes, PreviewCaller};
use crate::link_preview::{budget, cache, Engine};

/// What the request asked for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Ask {
    None,
    Auto,
    Object(Value),
}

/// Who is posting, as far as previews go.
pub(super) enum Poster {
    /// An App pass (or guest): never a preview.
    Guest,
    /// An agent passport: `"auto"` only.
    Agent(String),
    Person(PreviewCaller),
}

/// The preview to store and what the answer reports.
#[derive(Debug, Default)]
pub(super) struct Prepared {
    pub preview: Option<LinkPreview>,
    pub image: Option<Vec<u8>>,
    /// `linkPreviewRefused.code` (an `"auto"` that added nothing).
    pub refused: Option<String>,
    /// `linkPreviewImageDropped.code` (`stale` or `budget`).
    pub image_dropped: Option<&'static str>,
}

/// Parse `linkPreview` from the merged params (a JSON body's object rides
/// as its JSON text, as `context` does).
pub(super) fn param(params: &HashMap<String, String>) -> Result<Ask, CliResponse> {
    let Some(raw) = params.get("linkPreview").map(|s| s.trim()) else { return Ok(Ask::None) };
    if raw.is_empty() || raw == "null" {
        return Ok(Ask::None);
    }
    if raw == "auto" {
        return Ok(Ask::Auto);
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(v) if v.is_object() => Ok(Ask::Object(v)),
        _ => Err(usage("linkPreview is \"auto\" or a preview object {url, title?, siteName?, description?, canonicalUrl?, image?}")),
    }
}

/// `linkPreview` from the params, checked before anything is resolved: an
/// App pass never attaches a preview, in any form (the route is open to it).
pub(super) fn early(params: &HashMap<String, String>) -> Result<Ask, CliResponse> {
    let ask = param(params)?;
    if request_skin().is_some() && ask != Ask::None {
        return Err(guest_refused());
    }
    Ok(ask)
}

/// [`not_here`] when a preview was asked for.
pub(super) fn not_here_if(ask: &Ask) -> Option<CliResponse> {
    (*ask != Ask::None).then(not_here)
}

/// Who posts (the credential, never the body), then [`prepare`].
pub(super) fn prepare_for(
    ask: Ask,
    own_words: &str,
    bound: bool,
    principal: Option<&HookPrincipal>,
    session_author: &str,
) -> Result<Prepared, CliResponse> {
    let poster = if request_skin().is_some() {
        Poster::Guest
    } else if bound {
        Poster::Agent(principal.map(|p| p.workspace_uuid.clone()).unwrap_or_default())
    } else {
        let s = session_author.trim();
        Poster::Person(if s.is_empty() || s.eq_ignore_ascii_case("owner") {
            PreviewCaller::Owner
        } else {
            PreviewCaller::Login(s.to_string())
        })
    };
    prepare(ask, own_words, &poster)
}

/// The post's extras: the reply target and the prepared preview (its
/// picture bytes move into the write).
pub(super) fn extras(reply_to: Option<k2_core::overlay::ReplyTo>, p: &mut Prepared) -> k2_core::overlay::PostExtras {
    k2_core::overlay::PostExtras { reply_to, link_preview: p.preview.clone(), link_preview_image: p.image.take() }
}

/// The refusal on a door that doesn't carry previews (a ticket's
/// discussion, a project chat, a Voice & Chat only post).
pub(super) fn not_here() -> CliResponse {
    error_json("400 Bad Request", "link_preview_not_here", NOT_HERE)
}

/// [`not_here`]'s words (the Voice & Chat only door says the same).
pub(crate) const NOT_HERE: &str = "this conversation doesn't take link previews; post the words alone";

pub(super) fn guest_refused() -> CliResponse {
    error_json("403 Forbidden", "link_preview_refused", "App passes can't attach link previews")
}

fn sender_key(poster: &Poster) -> String {
    match poster {
        Poster::Guest => "guest".into(),
        Poster::Agent(ws) => PreviewCaller::Agent(ws.clone()).key(),
        Poster::Person(c) => c.key(),
    }
}

fn charge(poster: &Poster, out: &mut Prepared, bytes: Vec<u8>) {
    if budget::global().charge(&sender_key(poster), bytes.len()) {
        out.image = Some(bytes);
    } else {
        out.image_dropped = Some("budget");
        if let Some(p) = out.preview.as_mut() {
            p.image = None;
        }
    }
}

/// Check and resolve the ask against the sender's own words (before any
/// reply header). Runs the `"auto"` fetch now, before the overlay write
/// lock or the database lock is taken.
pub(super) fn prepare(ask: Ask, own_words: &str, poster: &Poster) -> Result<Prepared, CliResponse> {
    let mut out = Prepared::default();
    match (ask, poster) {
        (Ask::None, _) => Ok(out),
        (_, Poster::Guest) => Err(guest_refused()),
        (Ask::Object(_), Poster::Agent(_)) => Err(error_json(
            "403 Forbidden",
            "link_preview_auto_only",
            "an agent asks for a preview with linkPreview \"auto\" (the server fetches the first link in your words); it can't write one",
        )),
        (Ask::Object(v), Poster::Person(caller)) => {
            let mut p = LinkPreview::from_value(&v).map_err(|e| error_json("400 Bad Request", e.code, e.hint))?;
            if !lp::url_in_text(&p.url, own_words) {
                return Err(error_json(
                    "400 Bad Request",
                    "link_preview_not_in_text",
                    "linkPreview.url must be one of the links in your own words",
                ));
            }
            if let Some(img) = p.image.clone() {
                match cache::global().picture(&caller.key(), &p.url, &img.reference) {
                    Some(pic) => {
                        // The stored field is the daemon's own, whatever
                        // size the client claimed.
                        p.image = Some(pic.image_field());
                        out.preview = Some(p);
                        charge(poster, &mut out, pic.jpeg);
                        return Ok(out);
                    }
                    None => {
                        p.image = None;
                        out.image_dropped = Some("stale");
                    }
                }
            }
            out.preview = Some(p);
            Ok(out)
        }
        (Ask::Auto, Poster::Agent(_) | Poster::Person(_)) => {
            let caller = match poster {
                Poster::Agent(ws) => PreviewCaller::Agent(ws.clone()),
                Poster::Person(c) => c.clone(),
                Poster::Guest => unreachable!("matched above"),
            };
            if !lp_routes::previews_on() {
                out.refused = Some("previews_off".into());
                return Ok(out);
            }
            let Some(link) = lp::first_link(own_words) else {
                out.refused = Some("no_link".into());
                return Ok(out);
            };
            let allowed = match &caller {
                PreviewCaller::Agent(_) => lp_routes::allow_agent_auto(&caller.key()),
                _ => lp_routes::allow_person(&caller.key()),
            };
            if !allowed {
                out.refused = Some("rate_limited".into());
                return Ok(out);
            }
            match lp_routes::fetch_for(&caller, link, Engine::global(), cache::global()) {
                Ok((f, _)) => {
                    out.preview = Some(f.preview);
                    if let Some(pic) = f.picture {
                        charge(poster, &mut out, pic.jpeg);
                    }
                }
                Err(e) => out.refused = Some(lp_routes::public_error(e, &caller).short().to_string()),
            }
            Ok(out)
        }
    }
}

/// What an agent's read says beside a card: its text is the page's.
pub(crate) const UNTRUSTED_NOTE: &str = "untrusted page text the sending server fetched, not the sender's words";

/// Thread page items read with an agent passport (`k2 thread <addr>
/// --json` among them): each `linkPreview` gains `untrusted`, so an agent
/// reading the raw JSON is told what the card's text is. People's and
/// guests' reads are unchanged.
pub(super) fn label_for_agents(items: &mut Value) {
    if crate::caller_workspace::request_principal().is_none() {
        return;
    }
    for it in items.as_array_mut().into_iter().flatten() {
        if let Some(lp) = it.get_mut("doc").and_then(|d| d.get_mut("linkPreview")).and_then(Value::as_object_mut) {
            lp.insert("untrusted".into(), Value::String(UNTRUSTED_NOTE.into()));
        }
    }
}

/// Add the answer's report fields.
pub(super) fn report(body: &mut Value, prepared: &Prepared) {
    let Some(map) = body.as_object_mut() else { return };
    if let Some(code) = &prepared.refused {
        map.insert("linkPreviewRefused".into(), serde_json::json!({ "code": code }));
    }
    if let Some(code) = prepared.image_dropped {
        map.insert("linkPreviewImageDropped".into(), serde_json::json!({ "code": code }));
    }
}

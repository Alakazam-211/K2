//! `/cli/cards/*` (prd-permission-card-tiers-v1 §7.5, PT-A8): the card
//! answer record's read routes. They sit outside `/cli/permission/`, so
//! they answer whatever the admin switch says.
//!
//! | Route | Method | Who |
//! |---|---|---|
//! | `/cli/cards/answers?after_seq=&limit=(≤500)&workspace=&tier=&approver=` | GET | owner token, Owner/Admin login |
//! | `/cli/cards/answers/verify[?after_seq=]` | GET | same |
//! | `/cli/cards/agents[?workspace=]` | GET | same: each agent's two card switches |
//! | `/cli/cards/pending` | GET | an App user's own pass (`thread:read`), the owner token, Owner/Admin login: the general cards waiting on this caller (`cards.pending`, §10.2) |
//!
//! 0.47.2 (C-155): an agent or a shell tab reads its own workspace's
//! answers and switches (the workspace is its own; naming another is
//! `own_workspace_only`) and checks the record; its pending list stays
//! people's.
//!
//! Members and App passes are refused `cards_people_only`
//! (K5's in-daemon collectors call `k2_core::card_answers` directly).

use std::collections::HashMap;

use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use crate::cli_response::CliResponse;
use crate::caller_who::Who;
use crate::permission::answer::err;
use crate::routes::http;

pub(crate) const ANSWERS: &str = "/cli/cards/answers";
pub(crate) const VERIFY: &str = "/cli/cards/answers/verify";

pub(crate) const AGENTS: &str = "/cli/cards/agents";
pub(crate) const PENDING: &str = "/cli/cards/pending";

pub(crate) const ROUTES: &[&str] = &[ANSWERS, VERIFY, AGENTS, PENDING];
/// 0.47.2 (C-155): the reads an agent makes for its own workspace, on the
/// cell socket too (`k2 permission answers` asks the socket first).
#[cfg(unix)]
pub(crate) const AGENT_ROUTES: &[&str] = &[ANSWERS, VERIFY, AGENTS];

/// `cards.pending` (§10.2): the general cards waiting on this caller,
/// across the rooms it may read, as `{cards:[{addr, id, cardKind,
/// createdAt, expiresAt, shownSha256}]}`. An App user: only its readable
/// rooms and only cards it may answer now. The owner token or an
/// Owner/Admin login: every waiting general card.
pub(crate) fn pending(who: &Who, pass: Option<&k2_core::skin::SkinPass>) -> CliResponse {
    let now = k2_core::overlay::now_secs();
    let viewer = match who {
        Who::Owner => k2_core::permission::card::Viewer::OwnerToken,
        Who::Login { username, .. } => crate::permission::view::viewer_of_login(username),
        _ => k2_core::permission::card::Viewer::Guest { app: None },
    };
    // (project id, conversation id) pairs to look in.
    let rooms: Vec<(String, String)> = match pass {
        Some(p) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            p.rooms
                .iter()
                .filter(|r| p.has_cap_in_room(r, k2_core::skin::CAP_THREAD_READ))
                .filter_map(|r| {
                    let s = k2_core::db::schema::WorkspaceSession::get(&conn, r).ok().flatten()?;
                    let conv = s.session_id.filter(|c| !c.trim().is_empty())?;
                    Some((r.clone(), conv))
                })
                .collect()
        }
        None if who.is_admin() => Vec::new(),
        None => return err(403, CODE_PEOPLE_ONLY, "cards.pending is an App user's own list, or the owner's or an admin's"),
    };
    let waiting: Vec<(String, String)> = if pass.is_some() {
        rooms
            .iter()
            .flat_map(|(_, conv)| k2_core::overlay::waiting_cards(Some(conv), now).unwrap_or_default())
            .collect()
    } else {
        k2_core::overlay::waiting_cards(None, now).unwrap_or_default()
    };
    let mut out = Vec::new();
    for (conv, card) in waiting {
        let Ok(Some(doc)) = k2_core::overlay::get_thread_doc(&conv, &card) else { continue };
        let Some((tier, kind)) = crate::card_view::tier_kind(&doc) else { continue };
        if tier != "general" {
            continue;
        }
        let project = rooms.iter().find(|(_, c)| *c == conv).map(|(p, _)| p.clone()).or_else(|| crate::general_cards::project_of(&conv));
        let Some(project) = project else { continue };
        let looker = match pass {
            Some(p) => crate::card_view::Looker::Guest { pass: p, room: &project },
            None => crate::card_view::Looker::Person(&viewer),
        };
        if !crate::card_view::can_answer(&doc, tier, &kind, looker).0 {
            continue;
        }
        let expires = doc.choice.as_ref().and_then(|c| c.expires_at).or(doc.secret.as_ref().and_then(|s| s.expires_at));
        out.push(json!({
            "addr": crate::permission::present::workspace_handle(&project),
            "id": doc.id,
            "cardKind": kind,
            "createdAt": doc.created_at,
            "expiresAt": expires,
            "shownSha256": crate::card_audit::shown_of_doc(&doc),
        }));
    }
    CliResponse::ok_json(json!({ "ok": true, "cards": out }).to_string())
}

pub(crate) const CODE_PEOPLE_ONLY: &str = "cards_people_only";

/// Only with the card tiers on: off, these paths are unknown, as
/// before the tiers (the record itself is still written).
pub(crate) fn is_route(path: &str) -> bool {
    ROUTES.contains(&path) && k2_core::permission::gate::tiers_on()
}

/// Owner token, Owner or Admin login.
fn may_read(who: &Who) -> bool {
    who.is_admin()
}

pub(crate) fn handle(path: &str, who: &Who, is_post: bool, params: &HashMap<String, String>) -> CliResponse {
    if is_post {
        return err(405, "method_not_allowed", "use GET");
    }
    if path == PENDING {
        return pending(who, None);
    }
    // 0.47.2 (C-155): an agent (or its shell tab) reads its own workspace's
    // rows and switches: the workspace is its own, and naming another is
    // refused, never retargeted.
    let own = who.passport().map(|(ws, _)| ws.to_string());
    if own.is_none() && !may_read(who) {
        return err(
            403,
            CODE_PEOPLE_ONLY,
            "the card answer record is read by the owner or an admin, from a terminal outside the product or Settings",
        );
    }
    let num = |k: &str| params.get(k).and_then(|v| v.parse::<i64>().ok());
    let asked = |k: &str| params.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    if let (Some(ws), Some(w)) = (own.as_deref(), asked("workspace")) {
        if crate::permission::routes::workspace_id_of(&w).unwrap_or(w) != ws {
            return err(403, "own_workspace_only", "an agent reads its own workspace's card answers; a person reads any");
        }
    }
    let text = |k: &str| match (k, own.as_ref()) {
        ("workspace", Some(ws)) => Some(ws.clone()),
        _ => asked(k),
    };
    let Some(db) = k2_core::db::try_shared() else {
        return CliResponse::internal_error("the database isn't open");
    };
    match path {
        AGENTS => {
            let only = text("workspace").map(|w| crate::permission::routes::workspace_id_of(&w).unwrap_or(w));
            let agents: Vec<_> = k2_core::workspace::settings::agents_card_switches()
                .into_iter()
                .filter(|(id, ..)| only.as_deref().is_none_or(|o| o == id))
                .map(|(id, handle, name, general, admin)| json!({ "workspace": id, "handle": handle, "name": name, "general": general, "admin": admin }))
                .collect();
            CliResponse::ok_json(
                json!({
                    "agents": agents,
                    "cardTiers": k2_core::permission::gate::tiers_on(),
                    "generalCards": k2_core::permission::gate::general_server_on(),
                    "permissionCards": k2_core::permission::gate::server_on(),
                })
                .to_string(),
            )
        }
        VERIFY => {
            let conn = db.lock();
            let check = k2_core::card_answers::verify(&conn, num("after_seq").unwrap_or(0).max(0), Default::default());
            CliResponse::ok_json(json!(check).to_string())
        }
        _ => {
            let tier = text("tier");
            if let Some(t) = tier.as_deref() {
                if t != "general" && t != "admin" {
                    return err(400, "bad_tier", "tier is general or admin");
                }
            }
            let limit = num("limit").unwrap_or(100).clamp(1, k2_core::card_answers::PAGE_MAX as i64) as usize;
            let filter = k2_core::card_answers::Filter {
                after_seq: num("after_seq").unwrap_or(0).max(0),
                limit,
                // Resolved before the lock (it takes the lock itself).
                workspace: text("workspace").map(|w| crate::permission::routes::workspace_id_of(&w).unwrap_or(w)),
                tier,
                approver: text("approver"),
            };
            let conn = db.lock();
            match k2_core::card_answers::page(&conn, &filter) {
                Ok(rows) => {
                    let next = (rows.len() == limit).then(|| rows.last().map(|r| r.seq)).flatten();
                    CliResponse::ok_json(json!({ "rows": rows, "next_after_seq": next }).to_string())
                }
                Err(e) => CliResponse::internal_error(format!("read the card answer record: {e}")),
            }
        }
    }
}

/// The TCP arm (the dispatcher's role gate already ran for a login).
pub(crate) async fn serve(stream: &mut TcpStream, buf: &mut [u8], is_post: bool, p: &str, path: &str, query: &str, bearer: Option<&str>, owner_token: &str) {
    if !is_post {
        let _ = stream.read(buf).await;
    }
    let who = crate::caller_who::who_from_tcp(query, bearer, owner_token);
    let params = http::parse_params(path, query);
    let p = p.to_string();
    // An App user's own pass reaches `cards.pending` only (its catalog
    // row), with its Thread read rights.
    let token = http::extract_token(query).filter(|t| !t.is_empty()).or(bearer.filter(|t| !t.is_empty())).map(str::to_string);
    if p == PENDING && token.as_deref().is_some_and(k2_core::skin::is_skin_token) {
        let r = tokio::task::spawn_blocking(move || match token.as_deref().and_then(crate::apps::gateway::resolve_pass) {
            None => crate::skin_routes::revoked_skin_response(),
            Some(pass) if !pass.dispatcher_admits_cap(crate::skin_routes::THREAD_READ) => crate::skin_routes::missing_cap_response(crate::skin_routes::THREAD_READ),
            Some(pass) if !pass.session => err(403, "card_person_only", "only an App user's own sign-in lists the cards waiting on them; an App's own pass never can"),
            Some(pass) => pending(&Who::Wrong, Some(&pass)),
        })
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
        http::send_response(stream, r.status, r.content_type, &r.body).await;
        return;
    }
    let r = tokio::task::spawn_blocking(move || handle(&p, &who, is_post, &params))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
}

#[cfg(test)]
#[path = "cards_routes_tests.rs"]
mod tests;

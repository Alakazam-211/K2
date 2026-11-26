//! `/cli/cards/*` (prd-permission-card-tiers-v1 §7.5, PT-A8): the card
//! answer record's read routes. They sit outside `/cli/permission/`, so
//! they answer whatever the admin switch says.
//!
//! | Route | Method | Who |
//! |---|---|---|
//! | `/cli/cards/answers?after_seq=&limit=(≤500)&workspace=&tier=&approver=` | GET | owner token, Owner/Admin login |
//! | `/cli/cards/answers/verify[?after_seq=]` | GET | same |
//!
//! Agents, shell tabs, Members, App passes are refused `cards_people_only`
//! (K5's in-daemon collectors call `k2_core::card_answers` directly).

use std::collections::HashMap;

use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use crate::permission::answer::err;
use crate::routes::http;

pub(crate) const ANSWERS: &str = "/cli/cards/answers";
pub(crate) const VERIFY: &str = "/cli/cards/answers/verify";

pub(crate) const ROUTES: &[&str] = &[ANSWERS, VERIFY];

pub(crate) const CODE_PEOPLE_ONLY: &str = "cards_people_only";

pub(crate) fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

/// Owner token, Owner or Admin login.
fn may_read(who: &Who) -> bool {
    who.is_admin()
}

pub(crate) fn handle(path: &str, who: &Who, is_post: bool, params: &HashMap<String, String>) -> CliResponse {
    if is_post {
        return err(405, "method_not_allowed", "use GET");
    }
    if !may_read(who) {
        return err(
            403,
            CODE_PEOPLE_ONLY,
            "the card answer record is read by the owner or an admin, from a terminal outside the product or Settings",
        );
    }
    let num = |k: &str| params.get(k).and_then(|v| v.parse::<i64>().ok());
    let text = |k: &str| params.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let Some(db) = k2_core::db::try_shared() else {
        return CliResponse::internal_error("the database isn't open");
    };
    match path {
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
    let who = crate::compute_routes::who_from_tcp(query, bearer, owner_token);
    let params = http::parse_params(path, query);
    let p = p.to_string();
    let r = tokio::task::spawn_blocking(move || handle(&p, &who, is_post, &params))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
}

#[cfg(test)]
#[path = "cards_routes_tests.rs"]
mod tests;

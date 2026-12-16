//! The owner's card when the provider released this server's names
//! (multi-zone step A8; the core half is `k2_core::tunnel::names_release`).
//!
//! The tunnel is already stopped and nothing was deleted. The card says so
//! and offers one thing: unpair this server, the same release as Settings →
//! Network → Server handle (`POST /cli/tunnel/release`). It never unpairs by
//! itself, and it offers no way to keep serving a released name. Posted
//! like the other daemon cards ([`crate::overlay_routes::present_action_card`],
//! one waiting at a time); with no Thread anywhere, an owner ticket instead.
//! When the names come back, the card is taken down ([`clear`]).

use std::sync::OnceLock;

use serde_json::{json, Value as J};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::overlay;
use k2_core::tunnel::unpair::ReleaseMode;

/// The card action ([`crate::action_cards::run`]).
pub(crate) const CARD_ACTION: &str = "tunnel.names-released";
/// The card's one option.
pub(crate) const UNPAIR: &str = "Unpair this server";
const DEDUPE: &str = "tunnel-names-released";
/// The ticket's title when no workspace has a Thread.
const TICKET_TITLE: &str = "The provider withdrew this server's names";

/// What the card says.
pub(crate) const PROMPT: &str = "The provider withdrew this server's names, so it stopped \
     serving them. Nothing was deleted: its settings, tunnel token, key and certificate are \
     all kept, and it starts serving again on its own if the names return. To leave the \
     provider for good, unpair this server; unpairing deletes its tunnel identity and can't \
     be undone.";

/// The owner ticket's body when no workspace has a Thread.
pub(crate) fn ticket_body() -> String {
    format!(
        "{PROMPT}\n\nTo unpair: Settings → Network → Server handle → Advanced → Release in {PRODUCT_NAME}, or {CLI_NAME} tunnel release --confirm."
    )
}

/// The daemon's port, for the release (set once at boot by [`install`]).
static DAEMON_PORT: OnceLock<u16> = OnceLock::new();

/// Remember the daemon's port for the card's release.
pub(crate) fn install(daemon_port: u16) {
    let _ = DAEMON_PORT.set(daemon_port);
}

fn action() -> overlay::CardAction {
    overlay::CardAction {
        id: CARD_ACTION.to_string(),
        params: json!({}),
        dedupe: DEDUPE.to_string(),
        result: None,
        view: None,
    }
}

/// Post the card on the first workspace with a Thread, unless one waits
/// (an expired one is posted again). With no Thread anywhere, one owner
/// ticket (none while the same one is open).
pub(crate) fn present() {
    let projects = match k2_core::projects_ops::projects_list() {
        Ok(p) => p,
        Err(e) => {
            k2_core::log_debug!("[names-card] no workspaces to post on: {e}");
            return;
        }
    };
    for p in projects {
        match crate::overlay_routes::present_action_card(
            None,
            &p.id,
            PROMPT,
            &[UNPAIR],
            action(),
            false,
            overlay::now_secs() + overlay::DEFAULT_CARD_EXPIRY_SECS,
            crate::overlay_routes::CardAudience::AgentPost,
        ) {
            Ok(crate::overlay_routes::Presented::Card { .. })
            | Ok(crate::overlay_routes::Presented::Waiting { .. }) => return,
            Ok(crate::overlay_routes::Presented::NoThread) => {}
            Err(e) => k2_core::log_debug!("[names-card] card on {}: {e}", p.id),
        }
    }
    let ws = k2_core::db::AUDIT_SENTINEL_IDS[0];
    if open_tickets(ws).is_empty() {
        if let Err(e) = crate::feedback_routes::file_owner_notice(ws, "Tunnel", TICKET_TITLE, &ticket_body()) {
            k2_core::log_debug!("[names-card] owner ticket: {e}");
        }
    }
}

fn open_tickets(ws: &str) -> Vec<String> {
    k2_core::feedback::list_for_project(ws, &k2_core::feedback::ListFilter::Open)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.title == TICKET_TITLE)
        .map(|i| i.id)
        .collect()
}

/// The names came back: take down every waiting card and resolve the
/// ticket. Returns how many cards were taken down.
pub(crate) fn clear() -> usize {
    let now = overlay::now_secs();
    let projects = match k2_core::projects_ops::projects_list() {
        Ok(p) => p,
        Err(e) => {
            k2_core::log_debug!("[names-card] workspaces: {e}");
            Vec::new()
        }
    };
    let mut waiting = Vec::new();
    for conv in projects.iter().filter_map(|p| crate::overlay_routes::pinned_chat_of(&p.id)) {
        match overlay::waiting_cards(Some(&conv), now) {
            Ok(cards) => waiting.extend(cards),
            Err(e) => k2_core::log_debug!("[names-card] waiting cards on {conv}: {e}"),
        }
    }
    let mut n = 0;
    for (conv, card) in waiting {
        let ours = overlay::get_doc(&card)
            .ok()
            .flatten()
            .and_then(|d| d.choice.and_then(|c| c.action))
            .is_some_and(|a| a.id == CARD_ACTION);
        if !ours {
            continue;
        }
        match overlay::void_card(&conv, "", &card, None) {
            Ok(cb) => {
                crate::overlay_routes::publish_action_frame(&cb);
                n += 1;
            }
            Err(e) => k2_core::log_debug!("[names-card] take down {card}: {e}"),
        }
    }
    for id in open_tickets(k2_core::db::AUDIT_SENTINEL_IDS[0]) {
        if let Err(e) = k2_core::feedback::set_status(&id, "resolved") {
            k2_core::log_debug!("[names-card] resolve ticket {id}: {e}");
        }
    }
    n
}

/// The card's question is gone when the server was already unpaired
/// (Settings, the CLI): the card closes showing that.
pub(crate) fn decided_elsewhere() -> Option<(String, overlay::PostAuthor, J)> {
    let cfg = k2_core::tunnel::config::load().ok()?;
    if !k2_core::tunnel::unpair::released_state(&cfg) {
        return None;
    }
    Some((
        UNPAIR.to_string(),
        crate::overlay_routes::person_card_author("owner"),
        json!({ "message": "Already unpaired.", "elsewhere": true }),
    ))
}

/// The owner tapped Unpair. Only the owner token unpairs (as the release
/// route), and only while the names are still released: if they came back
/// in the meantime, nothing is done.
pub(crate) fn run_card(answer: &str, by: &str) -> Result<J, String> {
    run_card_with(answer, by, || release(ReleaseMode::Release))
}

pub(crate) fn run_card_with(
    answer: &str,
    by: &str,
    release: impl FnOnce() -> Result<J, String>,
) -> Result<J, String> {
    if answer != UNPAIR {
        return Err(format!("'{answer}' isn't an answer to this card"));
    }
    if !crate::session_author::is_owner_token(by) {
        return Err("Only the owner can unpair this server (Settings → Network → Server handle).".into());
    }
    let cfg = k2_core::tunnel::config::load()?;
    if !k2_core::tunnel::names_release::released(&cfg) {
        return Err(
            "This server's names are back and it serves again, so nothing was unpaired. To unpair anyway: Settings → Network → Server handle."
                .into(),
        );
    }
    let report = release()?;
    Ok(json!({ "message": "Unpaired. To use this server again, pair it in Settings → Network → Server handle.", "release": report }))
}

/// The release itself, on its own thread: it may make a blocking HTTP call
/// (the upstream report), which must never run on the async runtime.
fn release(mode: ReleaseMode) -> Result<J, String> {
    let port = *DAEMON_PORT.get().ok_or("the daemon's port isn't known yet")?;
    std::thread::spawn(move || crate::tunnel_identity_routes::release_blocking(mode, port))
        .join()
        .map_err(|_| "the release stopped unexpectedly".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::tunnel::config::TunnelConfig;
    use k2_core::tunnel::names;

    const PARTNER: &str = r#"{"names":[{"zone":"partner.example","fqdn":"alice.partner.example","features":{"e2e":true}}],"primaryZone":"partner.example","namesVersion":2,"namesStatus":"ok"}"#;
    const NONE: &str = r#"{"names":[],"namesVersion":3,"namesStatus":"none"}"#;

    fn seed() -> TunnelConfig {
        let cfg = TunnelConfig {
            token: "tok".to_string(),
            subdomain: "alice".to_string(),
            ..Default::default()
        };
        k2_core::tunnel::config::save(&cfg).expect("seed tunnel.json");
        names::reset_for_test();
        k2_core::tunnel::config::load().expect("load")
    }

    /// The tap unpairs only for the owner token, only with the card's one
    /// answer, and only while the names are still released.
    #[test]
    fn unpair_runs_only_for_the_owner_while_released() {
        let _home = crate::test_support::TempHome::new();
        let cfg = seed();
        let owner = crate::session_author::OWNER_TOKEN;
        let ran = std::cell::Cell::new(0);
        let release = || {
            ran.set(ran.get() + 1);
            Ok(json!({ "subdomain": "alice" }))
        };

        assert_eq!(names::apply_json_for_test(PARTNER, &cfg), names::ApplyOutcome::Replaced);
        let back = run_card_with(UNPAIR, owner, release).expect_err("names held: no unpair");
        assert!(back.contains("nothing was unpaired"), "{back}");

        assert_eq!(names::apply_json_for_test(NONE, &cfg), names::ApplyOutcome::Replaced);
        let other = run_card_with("Keep serving", owner, release).expect_err("one answer only");
        assert!(other.contains("isn't an answer"), "{other}");
        let login = run_card_with(UNPAIR, "zoe", release).expect_err("a login can't unpair");
        assert!(login.contains("Only the owner"), "{login}");
        assert_eq!(ran.get(), 0, "nothing released yet");

        let ok = run_card_with(UNPAIR, owner, release).expect("the owner unpairs");
        assert_eq!(ran.get(), 1);
        assert_eq!(ok["release"]["subdomain"], "alice", "{ok}");
        names::reset_for_test();
    }

    /// The card offers exactly one thing: unpair. Never a way to keep
    /// serving. Its words, and the ticket's, say what happened, that
    /// nothing was deleted, and that serving comes back on its own.
    #[test]
    fn the_card_offers_only_unpair_and_says_what_happened() {
        assert_eq!(UNPAIR, "Unpair this server");
        for text in [PROMPT.to_string(), ticket_body()] {
            for words in [
                "The provider withdrew this server's names, so it stopped serving them.",
                "Nothing was deleted: its settings, tunnel token, key and certificate are all kept",
                "it starts serving again on its own if the names return",
            ] {
                assert!(text.contains(words), "{words:?} missing from {text:?}");
            }
            assert!(!text.to_ascii_lowercase().contains("keep serving"), "{text}");
        }
        let body = ticket_body();
        assert!(body.contains(&format!("in {PRODUCT_NAME}, or {CLI_NAME} tunnel release --confirm")), "{body}");
    }
}

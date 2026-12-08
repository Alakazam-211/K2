//! `/cli/sessions/events?path=<workspace>` WebSocket endpoint.
//!
//! Push-driven session lifecycle stream. Wire format defined in
//! `session_events.rs::SessionEvent`. Session cwd events use
//! `session_events::cwd_matches_workspace`, the same rule as
//! `GET /cli/sessions/list-for-workspace`.
//!
//! Lifecycle:
//!   1. `main.rs::handle_connection` token-auths the request and
//!      extracts `?path=<workspace>` before handing the raw stream
//!      to `serve_session_events_connection`.
//!   2. Handshake via `tokio_tungstenite::accept_async`.
//!   3. Subscribe to the process-wide broadcast bus
//!      (`session_events::subscribe`).
//!   4. Emit a `hello` event immediately so the renderer knows the
//!      subscription is live and can decide whether to re-reconcile
//!      after a drop+reconnect.
//!   5. For each broadcast event whose `workspace_path` matches the
//!      subscriber's `path`, serialize + forward as JSON text.
//!   6. Ping/pong + graceful close mirror `sessions_grid_ws.rs` and
//!      `awareness_ws.rs`.
//!
//! Token check happens in the dispatcher (`main.rs`) before we're
//! called — same pattern as the other WS routes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::net::TcpStream;
use tokio::sync::broadcast::error::RecvError;
use tokio_tungstenite::tungstenite::Message;

use k2_core::log_debug;

use crate::hub_viewing;
use crate::inbox_stream::{self, InboxSet};
use crate::overlay_ws::OverlayFrame;
use crate::session_events::{self, SessionEvent};
use tokio::sync::broadcast;

/// Monotonically-increasing subscriber id generator. Used so each
/// `hello` event carries a unique id the renderer can log for
/// debug + dedupe across reconnects.
static NEXT_SUBSCRIBER_ID: AtomicU64 = AtomicU64::new(1);

/// Outbound `hello` frame sent immediately after WS handshake.
/// Distinct shape from `SessionEvent` because the renderer
/// special-cases it (acknowledges that subscription is live).
#[derive(Debug, Serialize)]
struct HelloEvent {
    kind: &'static str,
    workspace_path: String,
    subscriber_id: u64,
    /// 0.40.48: per-process daemon instance id (see `boot_status::
    /// instance_id`). Lets the renderer detect that a WS reconnect
    /// crossed a daemon restart and force a full re-snapshot instead of
    /// assuming subscription continuity.
    instance_id: &'static str,
}


/// WS handler entry point. Called by `main.rs::handle_connection`
/// after token auth + query parsing. `params` carries the parsed
/// query string; we require `path` and 400 on absence.
pub async fn serve_session_events_connection(
    stream: &mut TcpStream,
    params: HashMap<String, String>,
    owner_token: String,
) {
    // The token that authorized this connection. Re-validated on a timer
    // below so a revoked connect-user is dropped from this live event
    // stream within seconds (mirrors the grid-WS re-auth heartbeat).
    let token = params.get("token").cloned().unwrap_or_default();
    // 0.46.20: a login below Admin (Member, Voice & Chat) gets the session
    // frames of what it may use only (`session_origin::member_may_see_event`).
    let member = crate::session_origin::below_admin_login(Some(token.as_str()));
    let mut member_hidden: std::collections::HashSet<String> = std::collections::HashSet::new();

    // 0.39.7: stream borrowed (was owned). See events.rs.
    // Empty / missing `path` = the APP-LEVEL subscriber (0.39.39 #675). It is
    // NOT an error: `event_matches_workspace` treats an empty workspace_path as
    // the `/`-prefix rule, so the subscriber receives every app-level event
    // (agent/tunnel/active_changed/projects) AND every absolute-cwd event
    // (session_added/removed) — exactly what the renderer's `subscribeToActiveState`
    // consumer (which connects with `?path=`) needs. Rejecting it here silently
    // broke app-level events over K2 Connect (the local `daemon_events` Tauri
    // channel masked it on localhost, but that channel is 127.0.0.1-only, so a
    // remote host got nothing — no active-state, no ⌘J list, no sandbox orange-tab).
    let workspace_path = params.get("path").cloned().unwrap_or_default();

    let ws = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            log_debug!("[daemon/session_events_ws] handshake failed: {e}");
            return;
        }
    };
    let (mut write, mut read) = ws.split();

    let subscriber_id = NEXT_SUBSCRIBER_ID.fetch_add(1, Ordering::Relaxed);
    let mut rx = session_events::subscribe();
    // thread-typing-v1: who is typing in the Thread this socket views (taken
    // before the hello, so a viewer never misses a frame after its view).
    let mut typing_rx = crate::thread_typing::subscribe();

    // S1 presence — resolve WHO holds this socket and register it in the
    // process-wide presence registry. The dispatcher already auth-gated
    // the upgrade, so this is classification (owner token vs connect-user
    // session), not an auth check; a token revoked in the gate→here gap
    // resolves to None and we simply skip registration (the 5s re-auth
    // below will tear the socket down). The registration is held in a
    // DROP-GUARD so EVERY exit path of the loop — clean close, error
    // break, early return, panic unwind — deregisters and re-broadcasts
    // the roster; entries cannot leak.
    //
    // `close_rx` is the kick handle: `presence::close_connections_for`
    // (S3) fires the paired sender and the select-arm below closes the
    // socket immediately instead of waiting for the re-auth tick. When
    // the identity is unresolvable we keep the sender alive locally so
    // the (never-fired) receiver arm stays pending rather than erroring.
    let identity = crate::presence::resolve_identity(&token, &owner_token);
    // thread-read-v1 + homes-sync-v1: whose person-scoped frames this
    // socket may carry.
    let person = socket_person(identity.as_ref());
    // Whose `access_changed` this socket carries: a Connect login's own only.
    let login = socket_login(identity.as_ref());
    // inbox-stream-v1: the login a `thread_message` doc is projected for
    // (permission cards, `cards=` on the URL), as on its overlay socket.
    let viewer_login: Option<String> = match identity.as_ref() {
        Some(crate::presence::PresenceIdentity::Owner) => Some(k2_core::notify_prefs::OWNER.to_string()),
        Some(crate::presence::PresenceIdentity::ConnectUser { username, .. }) => Some(username.clone()),
        None => None,
    };
    let seen = crate::overlay_ws::socket_seen(&params, false, viewer_login.as_deref());
    let (close_tx, mut close_rx) = tokio::sync::watch::channel(false);
    let mut _unregistered_close_tx: Option<tokio::sync::watch::Sender<bool>> = None;
    let _presence_guard: Option<crate::presence::PresenceGuard> = match identity {
        Some(identity) => {
            let kind = if workspace_path.is_empty() {
                crate::presence::PresenceKind::AppSocket
            } else {
                crate::presence::PresenceKind::WorkspaceSocket {
                    path: workspace_path.clone(),
                }
            };
            Some(crate::presence::register(identity, kind, close_tx))
        }
        None => {
            log_debug!(
                "[daemon/session_events_ws] subscriber {} identity unresolved; \
                 not registered in presence",
                subscriber_id,
            );
            _unregistered_close_tx = Some(close_tx);
            None
        }
    };

    log_debug!(
        "[daemon/session_events_ws] subscriber {} attached for workspace={}",
        subscriber_id,
        workspace_path,
    );

    // The login's access is read before the hello, so a change after the
    // client's first read (it reads on hello) is one this socket hears.
    let _access_hold = match login.clone() {
        Some(l) => match tokio::task::spawn_blocking(move || crate::login_access_live::hold(&l)).await {
            Ok(held) => held,
            Err(e) => {
                log_debug!("[daemon/session_events_ws] subscriber {subscriber_id} access hold failed: {e}");
                None
            }
        },
        None => None,
    };

    // Send the hello immediately so the renderer can mark itself
    // subscribed before any session events arrive.
    let hello = HelloEvent {
        kind: HELLO_KIND,
        workspace_path: workspace_path.clone(),
        subscriber_id,
        instance_id: crate::boot_status::instance_id(),
    };
    if send_json(&mut write, &hello).await.is_err() {
        return;
    }

    // Re-auth heartbeat (see grid-WS). Every 5s, confirm the connecting
    // token is still valid; a revoked connect-user is kicked off this live
    // event stream rather than left subscribed until they disconnect.
    let mut auth_recheck =
        tokio::time::interval(std::time::Duration::from_secs(5));
    auth_recheck.tick().await; // burn the immediate first tick

    // S1 presence — liveness ping. Server-originated WS Ping every 10s;
    // if TWO consecutive pings go unanswered (no Pong for >25s — one
    // ping at t+10 unanswered through t+20, a second at t+20 unanswered
    // through t+30) we break, which drops the presence guard →
    // deregister + roster broadcast. Clean closes are instant via the
    // read-None arm; this catches yanked-network hard drops within ~30s
    // instead of the TCP timeout. Standard WS clients (tungstenite,
    // browsers) auto-Pong at the protocol level.
    const LIVENESS_PING_SECS: u64 = 10;
    const LIVENESS_DEADLINE_SECS: u64 = 25;
    let mut liveness_ping =
        tokio::time::interval(std::time::Duration::from_secs(LIVENESS_PING_SECS));
    liveness_ping.tick().await; // burn the immediate first tick
    let mut last_pong = std::time::Instant::now();

    // inbox-stream-v1: the subscribed set, its overlay receiver (taken
    // only once the client subscribes) and the debounced re-resolve.
    // The overlay receiver serves the inbox set AND the viewed chat
    // (hub-viewing-v1): taken when either starts, dropped when both end.
    let mut inbox: Option<InboxSet> = None;
    let mut inbox_rx: Option<broadcast::Receiver<OverlayFrame>> = None;
    let mut reresolve_at: Option<tokio::time::Instant> = None;
    // hub-viewing-v1: this socket's registry slot (dropped on every exit
    // path, which clears its view), its one view and the turn receiver.
    let mut views = hub_viewing::ViewState::default();
    // thread-typing-v1: this connection's send windows, one per Thread (8 s).
    let mut typing_throttle = crate::thread_typing::Throttle::default();

    let mut incoming = crate::socket_access::IncomingCheck::new(&token, &owner_token);
    loop {
        tokio::select! {
            frame = recv_inbox(&mut inbox_rx) => {
                let frame = match frame {
                    Ok(f) => f,
                    Err(RecvError::Lagged(n)) => {
                        // Never a close (that would cost every other kind on
                        // this socket): drop the backlog, keep the set and
                        // the view, and tell the phone to catch up.
                        log_debug!("[daemon/session_events_ws] subscriber {subscriber_id} overlay lagged {n}; reset");
                        inbox_rx = inbox_rx.map(|r| r.resubscribe());
                        if inbox.is_some() && write.send(Message::Text(inbox_stream::reset_json("lagged"))).await.is_err() {
                            break;
                        }
                        if let Some(conv) = views.view.as_ref().map(|v| v.conversation.clone()) {
                            // The view's frames may be lost too: a fresh
                            // viewing_ok (`rev` read after the resubscribe);
                            // the phone reads when `convRev` moved.
                            let c = conv.clone();
                            match tokio::task::spawn_blocking(move || hub_viewing::snapshot_blocking(&c)).await {
                                Ok(again) => {
                                    if let Some(v) = views.view.as_mut() {
                                        v.since_rev = again.rev;
                                    }
                                    if write.send(Message::Text(hub_viewing::ok_json(&conv, &again, Some("lagged")))).await.is_err() {
                                        break;
                                    }
                                }
                                Err(e) => {
                                    log_debug!("[daemon/session_events_ws] view re-ack failed: {e}");
                                    break;
                                }
                            }
                        }
                        continue;
                    }
                    Err(RecvError::Closed) => {
                        inbox_rx = None;
                        continue;
                    }
                };
                // One classify, one send: the inbox set first, then the
                // view (only frames its viewing_ok didn't cover).
                let hit = match inbox.as_ref().and_then(|set| inbox_stream::classify(&frame, set)) {
                    Some(h) => Some(h),
                    None => views.view.as_ref().and_then(|v| v.hit(&frame)),
                };
                let out = match hit {
                    None => None,
                    Some(inbox_stream::Hit::Thread { conversation }) => {
                        let doc = if crate::overlay_ws::needs_blocking(&frame, &seen) {
                            // A permission card: projected off the async worker.
                            let (f, s) = (frame.clone(), seen.clone());
                            match tokio::task::spawn_blocking(move || inbox_stream::doc_for_login(&f, &s)).await {
                                Ok(d) => d,
                                Err(e) => {
                                    // Never skip it silently: the phone resyncs.
                                    log_debug!("[daemon/session_events_ws] inbox projection failed: {e}");
                                    if write.send(Message::Text(inbox_stream::reset_json("projection"))).await.is_err() {
                                        break;
                                    }
                                    continue;
                                }
                            }
                        } else {
                            inbox_stream::doc_for_login(&frame, &seen)
                        };
                        Some(inbox_stream::thread_message(&conversation, frame.seq, &frame.id, frame.rev, doc))
                    }
                    Some(inbox_stream::Hit::Moved { from, to }) => {
                        if let Some(set) = inbox.as_mut() {
                            set.apply_move(&from, &to);
                        }
                        // A move moves the view (and its registry entry).
                        let followed = views.view.as_mut().and_then(|v| v.apply_move(&from, &to));
                        if let Some((old, new)) = followed {
                            hub_viewing::follow_move(&views, viewer_login.as_deref(), &old, &new).await;
                        }
                        Some(inbox_stream::moved_message(&from, &to, frame.seq, frame.rev))
                    }
                    Some(inbox_stream::Hit::Address { conversation, address, previous }) => {
                        // A subscribed address may now name another chat.
                        if inbox.as_ref().is_some_and(|set| !set.resolved.is_empty()) {
                            reresolve_at.get_or_insert_with(|| tokio::time::Instant::now() + RERESOLVE_DEBOUNCE);
                        }
                        Some(inbox_stream::address_message(&conversation, &address, &previous, frame.rev))
                    }
                };
                if let Some(text) = out {
                    if write.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
            }
            // thread-typing-v1: someone else typing in the viewed chat.
            // Lossy: a lag skips (a client holds a name for 10 s anyway).
            typed = typing_rx.recv() => {
                match typed {
                    Ok(f) => {
                        let Some(v) = views.view.as_ref() else { continue };
                        if !crate::thread_typing::for_socket(&f, &v.conversation, person.as_deref()) {
                            continue;
                        }
                        if write.send(Message::Text(crate::thread_typing::hub_wire(&f))).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(n)) => {
                        log_debug!("[daemon/session_events_ws] subscriber {subscriber_id} typing lagged {n}; skipped");
                    }
                    Err(RecvError::Closed) => {}
                }
            }
            // hub-viewing-v1: the viewed chat's turn frames.
            frame = recv_inbox(&mut views.activity_rx) => {
                match frame {
                    Ok(f) => {
                        let Some(v) = views.view.as_ref().filter(|v| v.owns_activity(&f)) else { continue };
                        if write.send(Message::Text(hub_viewing::activity_json(&v.conversation, &f))).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(n)) => {
                        // Never a silent skip (a lost end would leave the
                        // phone's bar stuck) and never a close: send the
                        // turn as it is now.
                        log_debug!("[daemon/session_events_ws] subscriber {subscriber_id} view activity lagged {n}; reset");
                        views.activity_rx = views.activity_rx.take().map(|r| r.resubscribe());
                        let Some(conv) = views.view.as_ref().map(|v| v.conversation.clone()) else { continue };
                        let c = conv.clone();
                        match tokio::task::spawn_blocking(move || crate::thread_activity::current_turn(&c)).await {
                            Ok(turn) => {
                                if write.send(Message::Text(hub_viewing::activity_reset_json(&conv, turn.as_ref()))).await.is_err() {
                                    break;
                                }
                            }
                            Err(e) => {
                                log_debug!("[daemon/session_events_ws] activity reset failed: {e}");
                                break;
                            }
                        }
                    }
                    Err(RecvError::Closed) => {
                        views.activity_rx = None;
                    }
                }
            }
            // hub-viewing-v1: no repeat within the registry's TTL ends the
            // view (its registry entry has lapsed with it).
            _ = sleep_until_opt(views.view.as_ref().map(|v| v.until())) => {
                hub_viewing::end(&mut views, &mut inbox_rx, inbox.is_some(), viewer_login.as_deref()).await;
            }
            _ = sleep_until_opt(reresolve_at) => {
                reresolve_at = None;
                let Some(mut set) = inbox.clone() else { continue };
                let changed = tokio::task::spawn_blocking(move || {
                    let changed = inbox_stream::reresolve(&mut set, &inbox_stream::resolve_for_login);
                    (changed, set)
                })
                .await;
                match changed {
                    Ok((true, set)) => {
                        let text = inbox_stream::subscribed_json(Some(&set), crate::overlay_ws::current_rev());
                        if inbox.is_some() {
                            inbox = Some(set);
                            if write.send(Message::Text(text)).await.is_err() {
                                break;
                            }
                        }
                    }
                    Ok((false, _)) => {}
                    Err(e) => log_debug!("[daemon/session_events_ws] inbox re-resolve failed: {e}"),
                }
            }
            _ = auth_recheck.tick() => {
                if !crate::routes::http::token_still_valid(&token, &owner_token) {
                    log_debug!(
                        "[daemon/session_events_ws] token revoked mid-session; \
                         closing events WS for subscriber {}",
                        subscriber_id,
                    );
                    // MS71: 4003 "revoked" — the client re-checks its login.
                    let _ = write.send(crate::presence::session_revoked_close_message()).await;
                    break;
                }
            }
            _ = liveness_ping.tick() => {
                if last_pong.elapsed()
                    > std::time::Duration::from_secs(LIVENESS_DEADLINE_SECS)
                {
                    log_debug!(
                        "[daemon/session_events_ws] subscriber {} missed 2 \
                         liveness pings; closing",
                        subscriber_id,
                    );
                    let _ = write.send(Message::Close(None)).await;
                    break;
                }
                if write.send(Message::Ping(Vec::new())).await.is_err() {
                    break;
                }
            }
            changed = close_rx.changed() => {
                // S1 presence — kick handle fired (S3 walks the registry
                // and fires each entry's sender) OR the sender vanished
                // (registry entry gone — shouldn't happen while we hold
                // the guard; treat as close). Either way: clean close.
                let (fired, kicked) = match changed {
                    Ok(()) => {
                        let fired = *close_rx.borrow_and_update();
                        (fired, fired)
                    }
                    Err(_) => (true, false),
                };
                if fired {
                    log_debug!(
                        "[daemon/session_events_ws] subscriber {} presence \
                         close handle fired; closing",
                        subscriber_id,
                    );
                    // MS71: a fired handle is the kick → 4001 "kicked", so
                    // the client stays signed out. A vanished sender is a
                    // plain close, as before.
                    let frame = if kicked {
                        crate::presence::kicked_close_message()
                    } else {
                        Message::Close(None)
                    };
                    let _ = write.send(frame).await;
                    break;
                }
            }
            recv = rx.recv() => {
                match recv {
                    Ok(event) => {
                        // inbox-stream-v1: a pinned Chat replaced or a chat
                        // renamed may move a subscribed address; re-resolve
                        // (debounced), whatever this socket's `?path=`.
                        if inbox.as_ref().is_some_and(|s| !s.resolved.is_empty() || !s.unknown.is_empty())
                            && inbox_stream_reresolves_on(&event)
                        {
                            reresolve_at.get_or_insert_with(|| tokio::time::Instant::now() + RERESOLVE_DEBOUNCE);
                        }
                        if !event_matches_workspace(&event, &workspace_path) {
                            continue;
                        }
                        if !person_may_see(&event, person.as_deref()) || !login_may_see(&event, login.as_deref()) {
                            continue;
                        }
                        // 0.46.20: a login below Admin never sees other
                        // people's shell tabs (ids, keys, titles).
                        if let Some(user) = member.as_deref() {
                            if !crate::session_origin::member_may_see_event(user, &event, &mut member_hidden) {
                                continue;
                            }
                        }
                        if send_json(&mut write, &event).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(n)) => {
                        // RL6 / A30: a subscriber that fell behind has
                        // lost frames it can't get back (an
                        // `activity_changed` `seq` gap among them). Close
                        // with 4008 so the client reconnects and re-pulls
                        // its snapshots, as `overlay_ws` does. Never 4001
                        // (kicked: the client would stay signed out).
                        log_debug!(
                            "[daemon/session_events_ws] subscriber {} lagged {n} events; closing 4008",
                            subscriber_id,
                        );
                        let _ = write.send(lagged_close_message()).await;
                        break;
                    }
                    Err(RecvError::Closed) => {
                        // Bus channel closed — only happens on daemon
                        // shutdown. Exit cleanly.
                        log_debug!(
                            "[daemon/session_events_ws] event bus closed for subscriber {}",
                            subscriber_id,
                        );
                        break;
                    }
                }
            }
            msg = read.next() => {
                // Security review L7: a client frame from a login is acted on
                // only while the login still clears this socket's floor (a
                // downgrade to Voice & Chat only closes it here, not on the tick).
                if !incoming.frame_ok(&msg) {
                    let _ = write.send(crate::presence::access_lost_close_message()).await;
                    break;
                }
                match msg {
                    Some(Ok(Message::Ping(p))) => {
                        if write.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        // S1 presence — liveness: the peer answered our
                        // server-originated Ping.
                        last_pong = std::time::Instant::now();
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let _ = write.send(Message::Close(frame)).await;
                        break;
                    }
                    Some(Ok(Message::Text(text))) => {
                        // inbox-stream-v1 + hub-viewing-v1: the two client
                        // messages this socket reads. Anything else is
                        // ignored, as before.
                        match inbox_stream::parse_subscribe(&text) {
                            None => match hub_viewing::parse(&text) {
                                // thread-typing-v1: `{"t":"typing","thread",
                                // "conversationId"?}` for the named Thread, else
                                // the one this socket views. No ack, no error.
                                None => {
                                    let Some((thread, named)) = crate::thread_typing::parse_hub_typing(&text) else { continue };
                                    let conv = named.or_else(|| views.view.as_ref().map(|v| v.conversation.clone()));
                                    let (Some(conv), Some(who)) = (conv, viewer_login.clone()) else { continue };
                                    let now = std::time::Instant::now();
                                    if !typing_throttle.due(&conv, now) {
                                        continue;
                                    }
                                    let c = conv.clone();
                                    let sent = tokio::task::spawn_blocking(move || {
                                        hub_viewing::authorize(Some(&who), &c).is_ok()
                                            && crate::thread_typing::typist_of_login(&who)
                                                .is_some_and(|typist| crate::thread_typing::on_frame(&c, &thread, typist))
                                    })
                                    .await
                                    .unwrap_or(false);
                                    if sent {
                                        typing_throttle.sent(&conv, now);
                                    }
                                }
                                Some(Err((code, hint))) => {
                                    if write.send(Message::Text(hub_viewing::error_json(code, &hint, None))).await.is_err() {
                                        break;
                                    }
                                }
                                Some(Ok(view_frame)) => {
                                    let sent = hub_viewing::on_frame(
                                        &mut write,
                                        &mut views,
                                        &mut inbox_rx,
                                        inbox.is_some(),
                                        viewer_login.as_deref(),
                                        view_frame,
                                    )
                                    .await;
                                    if sent.is_err() {
                                        break;
                                    }
                                }
                            },
                            Some(Err((code, hint))) => {
                                if write.send(Message::Text(inbox_stream::error_json(code, &hint))).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(want)) => {
                                // Take the receiver BEFORE `rev` and the
                                // resolve, so no frame after `rev` is missed.
                                if want != inbox_stream::Want::Off && inbox_rx.is_none() {
                                    inbox_rx = Some(crate::overlay_ws::subscribe());
                                }
                                let rev = crate::overlay_ws::current_rev();
                                let built = tokio::task::spawn_blocking(move || {
                                    inbox_stream::build_set(&want, &inbox_stream::resolve_for_login)
                                })
                                .await;
                                match built {
                                    Ok(set) => {
                                        if set.is_none() {
                                            // The view keeps the receiver.
                                            if views.view.is_none() {
                                                inbox_rx = None;
                                            }
                                            reresolve_at = None;
                                        }
                                        inbox = set;
                                        let text = inbox_stream::subscribed_json(inbox.as_ref(), rev);
                                        if write.send(Message::Text(text)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Err(e) => {
                                        log_debug!("[daemon/session_events_ws] inbox subscribe failed: {e}");
                                        let text = inbox_stream::error_json("internal", "the subscribe could not be resolved; send it again");
                                        if write.send(Message::Text(text)).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Some(Ok(_)) => {
                        // Binary inbound is not used by this protocol.
                    }
                    None => break,
                    Some(Err(e)) => {
                        log_debug!(
                            "[daemon/session_events_ws] read error: {e}"
                        );
                        break;
                    }
                }
            }
        }
    }

    log_debug!(
        "[daemon/session_events_ws] subscriber {} detached (workspace={})",
        subscriber_id,
        workspace_path,
    );
}

/// inbox-stream-v1: how long a re-resolve waits after its trigger (a
/// burst of project events re-resolves once).
const RERESOLVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(1);

/// The events after which a subscribed address may answer at another
/// conversation (a new pinned Chat, a renamed or added session).
pub(crate) fn inbox_stream_reresolves_on(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::ProjectsChanged {} | SessionEvent::SessionAdded { .. } | SessionEvent::SessionAddressChanged { .. }
    )
}

/// The overlay receiver's next frame, or never when not subscribed.
async fn recv_inbox(rx: &mut Option<broadcast::Receiver<OverlayFrame>>) -> Result<OverlayFrame, RecvError> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

/// Sleep until `at`, or never.
async fn sleep_until_opt(at: Option<tokio::time::Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

/// May a socket held by `socket_person` see this event? Person-scoped
/// events (thread-read-v1 read frames, homes-sync-v1 Homes frames) go
/// only to their own person; every other event is unaffected.
pub(crate) fn person_may_see(event: &SessionEvent, socket_person: Option<&str>) -> bool {
    match event.person() {
        None => true,
        Some(p) => socket_person == Some(p),
    }
}

/// May a socket held by `socket_login` see this event? A login-scoped
/// event (`access_changed`) goes only to sockets of that very login; the
/// owner token (`None`) and every other login get none. Every other event
/// is unaffected.
pub(crate) fn login_may_see(event: &SessionEvent, socket_login: Option<&str>) -> bool {
    match event.login() {
        None => true,
        Some(l) => socket_login == Some(l),
    }
}

/// The Connect login that holds a socket: `None` for the owner token and
/// an unresolved credential.
pub(crate) fn socket_login(identity: Option<&crate::presence::PresenceIdentity>) -> Option<String> {
    match identity? {
        crate::presence::PresenceIdentity::Owner => None,
        crate::presence::PresenceIdentity::ConnectUser { username, .. } => Some(username.clone()),
    }
}

/// The person key of the identity that holds a socket (`None` when it
/// could not be resolved).
pub(crate) fn socket_person(identity: Option<&crate::presence::PresenceIdentity>) -> Option<String> {
    let username = match identity? {
        crate::presence::PresenceIdentity::Owner => return Some(k2_core::notify_prefs::OWNER.to_string()),
        crate::presence::PresenceIdentity::ConnectUser { username, .. } => username,
    };
    socket_login_person(k2_core::notify_prefs::People::load().ok().as_ref(), username)
}

/// A Connect login's socket person: only a linked login is the owner,
/// never a username match. An unlinked login literally named `owner` gets
/// no person (no person-scoped frames: they'd be the owner's).
pub(crate) fn socket_login_person(people: Option<&k2_core::notify_prefs::People>, username: &str) -> Option<String> {
    match people {
        Some(p) => p.login_person_key(username),
        // Can't read the roster: a login is its own name (never another
        // person's frames), and `owner` is nobody's.
        None => k2_core::notify_prefs::People::default().login_person_key(username),
    }
}

/// RL6 / A30: the close code for a subscriber that fell behind the bus.
/// The client reconnects (any close but a kick does) and its hello
/// handlers re-pull truth. Distinct from 4001 (kicked) and 4003 (revoked).
pub const LAGGED_CLOSE_CODE: u16 = 4008;

/// The close frame for a lagged subscriber ([`LAGGED_CLOSE_CODE`]).
pub fn lagged_close_message() -> Message {
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(LAGGED_CLOSE_CODE),
        reason: std::borrow::Cow::Borrowed("lagged"),
    }))
}

/// The `kind` of the handshake frame. Not a `SessionEvent` variant; the
/// shared registry (`src/shared/session-event-kinds.json`) lists it with
/// class `handshake`.
pub(crate) const HELLO_KIND: &str = "hello";

/// The routing class of one event, as a pure function (no database):
/// `None` = APP-LEVEL (forwarded to every subscriber whatever its
/// `?path=`), `Some(path)` = WORKSPACE-SCOPED by the cwd rule against that
/// path. The shared registry's `app` / `workspace` classes are checked
/// against this in `session_event_kinds_match_shared_registry`.
pub(crate) fn event_scope_path(event: &SessionEvent) -> Option<&str> {
    match event {
        SessionEvent::SessionAdded { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::SessionRemoved { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::SessionRenamed { workspace_path: cwd, .. } => Some(cwd),
        // task #672 — ActiveChanged is APP-LEVEL (the canonical Active
        // union for the whole daemon), not tied to one workspace path.
        // Forward it to EVERY subscriber so each client mirrors the
        // global set regardless of which `?path=` it subscribed under.
        SessionEvent::ActiveChanged { .. } => None,

        // 0.39.39 (#675) APP-LEVEL events — daemon-global state with no
        // single workspace. Forward to EVERY subscriber so each client
        // mirrors the truth regardless of `?path=`. The renderer's
        // app-level consumers filter by `kind`.
        //   - TunnelStatusChanged — one tunnel per daemon.
        //   - TunnelSubdomainsChanged — same: the nested-subdomain map
        //     belongs to the daemon's ONE tunnel, not any workspace.
        //   - AgentStatusChanged  — keyed by paneId (the v2 session id),
        //     not a workspace path; `workspacePath` rides along for
        //     attribution only.
        SessionEvent::TunnelStatusChanged { .. }
        | SessionEvent::TunnelSubdomainsChanged { .. }
        | SessionEvent::TunnelIdentityChanged { .. }
        | SessionEvent::PublishServicesChanged { .. }
        | SessionEvent::WorkspaceResourcesChanged { .. }
        | SessionEvent::AgentStatusChanged { .. } => None,

        // Agent rename / recolor / re-image — APP-LEVEL (the
        // WorkspaceResourcesChanged convention): the sidebar, Home and
        // Settings of every client show every agent, not only the one
        // under their `?path=`.
        SessionEvent::AgentIdentityChanged { .. } => None,

        // 0.39.45 (GH #18/#26) APP-LEVEL — the registered project set
        // changed. Every client re-fetches its project list; there is
        // no single workspace to scope to (the new project isn't in
        // any subscriber's `?path=` yet, by definition).
        SessionEvent::ProjectsChanged {} => None,
        // Thread push prefs: app-level, payload-free refetch (TP21).
        SessionEvent::NotifyPrefsChanged {} => None,
        // 0.46.8 person pictures: app-level, every client shows every person.
        SessionEvent::PersonPictureChanged { .. } => None,
        // 0.40.38 — chat-history refetch signal: app-level, all subscribers.
        SessionEvent::ChatHistoryChanged {} => None,
        // 0.40.150 — token-usage ledger grew: app-level refetch signal
        // (no workspace scope; the live log is machine-wide).
        SessionEvent::TokenUsageChanged {} => None,
        SessionEvent::LlmAccountsChanged { .. } => None,
        // 0.46.17 — an agent ran out of usage: app-level (Home lists every agent).
        SessionEvent::LlmOutOfUsage { .. } => None,
        // 0.46.17 — a heartbeat turned off or paused: app-level, like out of usage.
        SessionEvent::HeartbeatTurnedOff { .. } => None,
        // Usage v2 — limits written: app-level refetch signal.
        SessionEvent::SubscriptionUsageChanged { .. } => None,
        // Zen v1 — `~/.k2/zen` changed: app-level, payload-free refetch.
        SessionEvent::ZenChanged {} => None,
        // 0.46.4 — the Agents widget's order/pins: app-level, payload-free.
        SessionEvent::ZenAgentsOrderChanged {} => None,
        // Garden v3 — a source changed: app-level, payload-free but `rev`.
        SessionEvent::SourcesChanged { .. } => None,
        // Garden data — a widget keyspace changed: app-level, space + rev only.
        SessionEvent::GardenDataChanged { .. } => None,
        SessionEvent::GrokbotsChanged { .. } => None,
        // A11 — hook install problems: daemon-global, every client may toast.
        SessionEvent::HooksInstallFailed { .. } => None,
        // S4 (RL2) — activity rows: app-level like the compat events below;
        // a client maps rows to its own tabs and rooms.
        SessionEvent::ActivityChanged { .. } => None,
        // 0.40.39 — daemon-side activity: app-level (the store maps
        // agent/pane keys itself; spinners exist on every host's UI).
        SessionEvent::SessionActivityChanged { .. } => None,

        // S1 presence — APP-LEVEL (the ActiveChanged convention): the
        // connected-users roster is daemon-global truth.
        SessionEvent::PresenceChanged { .. } => None,

        // 0.40.34 — APP-LEVEL: a URL-open request has no workspace; it
        // must reach every connected app (local AND across the K2
        // Connect tunnel) so SOME viewer opens it in a browser tab.
        SessionEvent::OpenUrl { .. } => None,

        // Remote live-update fix — APP-LEVEL: project groups + feedback
        // are daemon-global sets (a group spans workspaces; the feedback
        // badge counts across all of them). The legacy `project-group:*` /
        // `feedback:*` HookEvents ride the loopback-only /events bus and
        // never cross the tunnel.
        SessionEvent::ProjectGroupsChanged { .. } => None,
        SessionEvent::FeedbackChanged { .. } => None,
        // 0.46.11 — Send feedback to K2: one outbox row's state (id and
        // state only); the server's outbox has no workspace.
        SessionEvent::ProductFeedbackStatus { .. } => None,
        // 0.46.4 — held App requests are box-global (the owner's list).
        SessionEvent::AppApprovalsChanged { .. } => None,
        // Multiplayer cores are box-wide switches (every client).
        SessionEvent::DocCoresChanged { .. } => None,
        // Like FsChanged: a client with that file open matches workspace and rel.
        SessionEvent::BoardFileChanged { .. } => None,
        // Like BoardFileChanged: a client with that blob doc open matches
        // projectId and rel (layer panel, comment pins, roster claims).
        SessionEvent::DocStructureChanged { .. } => None,
        // Like DocStructureChanged: a client with that file open matches
        // workspace and rel, and shows the notice once.
        SessionEvent::DocConflictCopy { .. } => None,
        // Like DocConflictCopy: a client with that file open matches
        // workspace and rel, and re-reads the file's bytes.
        SessionEvent::DocVersionChanged { .. } => None,
        // prd-app-tickets-websocket-v1 — APP-LEVEL like FeedbackChanged.
        // The desktop board ignores it (it refetches on feedback_changed);
        // the app activity socket maps it per room on projectId.
        SessionEvent::TicketChanged { .. } => None,

        // K2 Mail — APP-LEVEL: the mail server / domains / approvals
        // queue are daemon-global owner surface, not tied to one
        // workspace. Same routing class as FeedbackChanged so a
        // remote Settings→Email page refetches live.
        SessionEvent::MailChanged { .. } => None,

        // prd-heartbeat-when-v1 §4.5 — APP-LEVEL: Settings → Jobs lists
        // every workspace's jobs; the drawer matches on projectId.
        SessionEvent::JobsChanged { .. } => None,

        // Sew on K2 (S29 K14) — APP-LEVEL: one Sew server per box.
        SessionEvent::SewChanged { .. } => None,

        // The Org Chart — APP-LEVEL: one chart per server.
        SessionEvent::OrgChartChanged { .. } => None,

        // prd-dns-pending-and-cutover-safety-v1 DN12e — APP-LEVEL: custom
        // domains are host-wide (Settings → Network → Custom Domains), not tied
        // to one workspace.
        SessionEvent::DomainsChanged { .. } => None,

        // 0.45.2 — APP-LEVEL: the pinned-peer store is host-wide.
        SessionEvent::FederationPeersChanged { .. } => None,

        // Remote Session Layer 0 — APP-LEVEL: denial audit is
        // daemon-global owner visibility (no workspace scope).
        SessionEvent::RemoteSessionAccessDenied { .. } => None,

        // Files-drawer multi-writer live refresh — APP-LEVEL (the
        // ChatHistory / ProjectsChanged convention): every thin client
        // must learn about agent writes + other-client FS mutations.
        // Carries workspacePath+paths; FileTree filters against its own
        // rootPath. APP-LEVEL because the empty-`?path=` app socket is
        // always live, while a per-workspace subscription is not
        // guaranteed for the Files drawer.
        SessionEvent::FsChanged { .. } => None,

        // Changes tab v1 — APP-LEVEL like FsChanged: the Changes tab and
        // a pinned room filter on workspacePath themselves.
        SessionEvent::GitChanged { .. } => None,
        // Changes tab v1.1 (C5): app-level too; clients filter themselves.
        SessionEvent::GitNotesChanged { .. } => None,
        SessionEvent::OpenChanges { .. } => None,
        // Mobile dev (0.46.6): app-level; clients match the workspace.
        SessionEvent::SimState { .. } | SessionEvent::OpenMobile { .. } | SessionEvent::SimHold { .. } => None,
        // Remote desktop: app-level; one desktop per machine.
        SessionEvent::DesktopState { .. } | SessionEvent::OpenDesktop { .. } => None,
        // Room-scope R9/R16 (0.46.1) — APP-LEVEL refetch signals for owner
        // clients; Apps get them per room on the activity socket.
        SessionEvent::RoomMembersChanged { .. } => None,
        SessionEvent::AppDeployed { .. } => None,
        // thread-read-v1 + homes-sync-v1: path-wise app-level; the socket
        // loop also checks `SessionEvent::person` so only that person's
        // sockets get them.
        SessionEvent::ThreadRead(_) | SessionEvent::ProjectRead(_) => None,
        SessionEvent::HomesChanged { .. } | SessionEvent::HomesDeviceRemoved { .. } => None,
        // stash-sync-v1: person-scoped like the Homes frames.
        SessionEvent::StashChanged { .. } => None,
        // Agent live docs (0.47.2): person-scoped like the Homes frames.
        SessionEvent::OpenDoc { .. } => None,
        // 0.46.6 pair success: person-scoped to the code's minter like the
        // Homes frames.
        SessionEvent::PairCodeChanged { .. } => None,
        // Voice rooms (preview): one box-wide rooms list, APP-LEVEL.
        SessionEvent::VoiceRoomsChanged { .. } => None,
        // The setup checklist: path-wise app-level; person-scoped when it
        // names a person (the socket loop checks `SessionEvent::person`).
        SessionEvent::FirstRunChanged { .. } => None,
        // A login's own access: path-wise app-level; the socket loop sends
        // it only to that login's sockets (`SessionEvent::login`).
        SessionEvent::AccessChanged { .. } => None,
        // The successor signal: app-level like the setup checklist,
        // person-scoped on hide and show.
        SessionEvent::SuccessorChanged { .. } => None,

        // 0.39.39 WORKSPACE-SCOPED events — each carries a project path
        // in `workspace_path`; the cwd-prefix filter routes them to the
        // matching subscriber exactly like SessionAdded/Removed.
        SessionEvent::ReviewQueueChanged { workspace_path: cwd } => Some(cwd),
        SessionEvent::ReviewChanged { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::TabTitleChanged { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::SessionAddressChanged { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::TabOrderChanged { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::HeartbeatStateChanged { workspace_path: cwd, .. } => Some(cwd),
        SessionEvent::HeartbeatRosterChanged { workspace_path: cwd, .. } => Some(cwd),
    }
}

/// Apply the same workspace filter as `list-for-workspace`. Documented
/// and unit-tested in
/// `session_events::tests::workspace_path_filter_rules_match_cli_endpoint`.
fn event_matches_workspace(event: &SessionEvent, workspace_path: &str) -> bool {
    let cwd = match event_scope_path(event) {
        None => return true,
        Some(cwd) => cwd,
    };
    // A failed load is not an empty registry. An empty list makes every
    // longest-prefix match, so a nested project would show up here again.
    // On that error only, keep the path-boundary rule so this workspace's
    // own session_added / session_removed still arrive. A successful empty
    // registry still goes through the predicate.
    match k2_core::projects_ops::projects_list() {
        Ok(rows) => {
            let paths: Vec<String> = rows.into_iter().map(|p| p.path).collect();
            session_events::cwd_matches_workspace(cwd, workspace_path, &paths)
        }
        Err(e) => {
            log_debug!(
                "[daemon/session_events_ws] projects_list failed ({e}); \
                 path-boundary match only"
            );
            session_events::cwd_path_boundary_matches(cwd, workspace_path)
        }
    }
}

async fn send_json<W, T>(write: &mut W, msg: &T) -> Result<(), ()>
where
    W: futures_util::SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    T: Serialize,
{
    let text = match serde_json::to_string(msg) {
        Ok(s) => s,
        Err(e) => {
            log_debug!(
                "[daemon/session_events_ws] serialize failed: {e}"
            );
            return Err(());
        }
    };
    write.send(Message::Text(text.into())).await.map_err(|e| {
        log_debug!("[daemon/session_events_ws] send failed: {e}");
    })
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_events::SessionEvent;

    fn added(cwd: &str) -> SessionEvent {
        SessionEvent::SessionAdded {
            workspace_path: cwd.into(),
            pane_group_id: Some("pg".into()),
            agent_name: "tab-pg".into(),
            command: None,
            args: vec![],
            session_id: "00000000-0000-0000-0000-000000000000".into(),
            is_v2: true,
            sandbox_backend: None,
            label: None,
            label_locked: false,
        }
    }

    fn removed(cwd: &str) -> SessionEvent {
        SessionEvent::SessionRemoved {
            workspace_path: cwd.into(),
            pane_group_id: Some("pg".into()),
            agent_name: "tab-pg".into(),
        }
    }

    #[test]
    fn matches_exact_path() {
        assert!(event_matches_workspace(&added("/x/foo"), "/x/foo"));
    }

    #[test]
    fn matches_subdirectory_of_workspace() {
        assert!(event_matches_workspace(&added("/x/foo/bar"), "/x/foo"));
    }

    #[test]
    fn rejects_sibling_with_shared_prefix() {
        // Same bug the cli endpoint was bitten by — /x/foo must NOT
        // match a session under /x/foo-website.
        assert!(!event_matches_workspace(&added("/x/foo-website/x"), "/x/foo"));
    }

    #[test]
    fn rejects_unrelated_path() {
        assert!(!event_matches_workspace(&removed("/x/other"), "/x/foo"));
    }

    #[test]
    fn trailing_slash_tolerance() {
        assert!(event_matches_workspace(&added("/x/foo/"), "/x/foo"));
        assert!(event_matches_workspace(&added("/x/foo"), "/x/foo/"));
    }

    // ── 0.39.39 routing classes ──────────────────────────────────────

    #[test]
    fn app_level_events_forward_to_every_subscriber() {
        // Tunnel / agent-status are daemon-global: must match ANY
        // ?path= (same rule as ActiveChanged).
        let tunnel = SessionEvent::TunnelStatusChanged {
            running: true,
            public_url: None,
        };
        // URLs & Ports — the nested-subdomain map is the daemon's one
        // tunnel's, same routing class as TunnelStatusChanged.
        let tunnel_subs = SessionEvent::TunnelSubdomainsChanged {
            primary: "rosita".into(),
            targets: std::collections::HashMap::new(),
        };
        let agent = SessionEvent::AgentStatusChanged {
            pane_id: "t".into(),
            tab_id: "tab".into(),
            status: "start".into(),
            workspace_path: None,
        };
        // S1 presence — the roster is daemon-global, same routing class.
        let presence = SessionEvent::PresenceChanged { roster: vec![], colors: Default::default(), names: Default::default() };
        // 0.40.34 — a URL-open request must reach every subscriber.
        let open_url = SessionEvent::OpenUrl {
            url: "https://example.com".into(),
            source: "shim".into(),
        };
        // Remote live-update fix — project-group + feedback refetch
        // signals are daemon-global, same routing class.
        let project_groups = SessionEvent::ProjectGroupsChanged {
            reason: "members-changed".into(),
            group_id: Some("g-1".into()),
        };
        let feedback = SessionEvent::FeedbackChanged {
            reason: "created".into(),
        };
        // K2 Mail — the mail refetch signal is daemon-global too.
        let mail = SessionEvent::MailChanged {
            reason: "send-decided".into(),
        };
        // Remote Session Layer 0 — denial audit is daemon-global.
        let remote_denied = SessionEvent::RemoteSessionAccessDenied {
            principal_label: "owner".into(),
            reason: "off".into(),
            code: "REMOTE_SESSIONS_DISABLED".into(),
            ts: 0,
        };
        // Files-drawer multi-writer — APP-LEVEL with payload.
        let fs_changed = SessionEvent::FsChanged {
            workspace_path: "/x/foo".into(),
            paths: vec!["/x/foo/a.rs".into()],
        };
        let publish_changed = SessionEvent::PublishServicesChanged {
            project_id: "proj-uuid".into(),
        };
        let resources_changed = SessionEvent::WorkspaceResourcesChanged {
            workspace_id: "proj-uuid".into(),
        };
        // prd-heartbeat-when-v1 §4.5: Settings → Jobs lists every workspace.
        let jobs_changed = SessionEvent::JobsChanged { workspace_path: "/x/foo".into(), project_id: "p".into() };
        for ev in [
            &jobs_changed,
            &tunnel,
            &tunnel_subs,
            &agent,
            &presence,
            &open_url,
            &project_groups,
            &feedback,
            &mail,
            &remote_denied,
            &fs_changed,
            &publish_changed,
            &resources_changed,
        ] {
            assert!(event_matches_workspace(ev, "/x/foo"));
            assert!(event_matches_workspace(ev, "/totally/unrelated"));
            assert!(event_matches_workspace(ev, ""));
        }
    }

    #[test]
    fn workspace_scoped_events_use_prefix_filter() {
        let review = SessionEvent::ReviewChanged {
            workspace_path: "/x/foo".into(),
            agent: None,
        };
        let queue = SessionEvent::ReviewQueueChanged {
            workspace_path: "/x/foo".into(),
        };
        let title = SessionEvent::TabTitleChanged {
            workspace_path: "/x/foo".into(),
            project: "p".into(),
            tab_id: "t".into(),
            title: "T".into(),
            locked: false,
        };
        let order = SessionEvent::TabOrderChanged {
            workspace_path: "/x/foo".into(),
            project: "p".into(),
            workspace: "w".into(),
            revision: 1,
        };
        let hb = SessionEvent::HeartbeatStateChanged {
            workspace_path: "/x/foo".into(),
            project: "p".into(),
            agent: "a".into(),
            live: true,
        };
        let hb_roster = SessionEvent::HeartbeatRosterChanged {
            workspace_path: "/x/foo".into(),
            project_id: "p".into(),
        };
        for ev in [&review, &queue, &title, &order, &hb, &hb_roster] {
            // Matches its own workspace + descendants.
            assert!(event_matches_workspace(ev, "/x/foo"));
            assert!(event_matches_workspace(ev, "/x"));
            // Sibling with shared prefix must NOT match.
            assert!(!event_matches_workspace(ev, "/x/foobar"));
            // Unrelated workspace must NOT match.
            assert!(!event_matches_workspace(ev, "/y/bar"));
        }
    }

    // ── Home 0.43.2 (Z24, T4.1) — the shared kind registry ──────────

    /// The registry both sides read: wire `kind` → `app` | `workspace` |
    /// `handshake`.
    const REGISTRY_JSON: &str = include_str!("../../../src/shared/session-event-kinds.json");

    /// This crate's own source, read so a NEW enum variant fails the test
    /// even before anyone writes a sample for it.
    const SESSION_EVENTS_SRC: &str = include_str!("session_events.rs");

    /// One sample of every `SessionEvent` variant. A workspace-scoped
    /// sample carries `/x/foo`.
    fn one_of_every_variant() -> Vec<SessionEvent> {
        vec![
            added("/x/foo"),
            removed("/x/foo"),
            SessionEvent::SessionRenamed {
                workspace_path: "/x/foo".into(),
                pane_group_id: None,
                title: "t".into(),
            },
            SessionEvent::ActiveChanged { active_project_ids: vec![], active_window_hours: 24 },
            SessionEvent::AgentStatusChanged {
                pane_id: "sid".into(),
                tab_id: "tab".into(),
                status: "start".into(),
                workspace_path: Some("/x/foo".into()),
            },
            SessionEvent::SessionActivityChanged {
                workspace_path: "/x/foo".into(),
                agent_name: "tab-pg".into(),
                pane_group_id: Some("pg".into()),
                status: "working".into(),
            },
            SessionEvent::ReviewQueueChanged { workspace_path: "/x/foo".into() },
            SessionEvent::ReviewChanged { workspace_path: "/x/foo".into(), agent: None },
            SessionEvent::TunnelStatusChanged { running: false, public_url: None },
            SessionEvent::TunnelSubdomainsChanged {
                primary: String::new(),
                targets: std::collections::HashMap::new(),
            },
            SessionEvent::TunnelIdentityChanged {
                previous_subdomain: Some("afs".into()),
                subdomain: Some("rig1-mac".into()),
                public_url: Some("https://rig1-mac.k2.dev".into()),
                running: true,
                ok: true,
            },
            SessionEvent::PublishServicesChanged { project_id: "p".into() },
            SessionEvent::WorkspaceResourcesChanged { workspace_id: "p".into() },
            SessionEvent::AgentIdentityChanged {
                project_id: "p".into(),
                workspace_path: "/x/foo".into(),
                fields: vec!["displayName".into()],
                name: "n".into(),
                display_name: "n".into(),
                handle: "h".into(),
                color: String::new(),
            },
            SessionEvent::TabTitleChanged {
                workspace_path: "/x/foo".into(),
                project: "p".into(),
                tab_id: "t".into(),
                title: "T".into(),
                locked: false,
            },
            SessionEvent::SessionAddressChanged {
                workspace_path: "/x/foo".into(),
                pane_group_id: Some("pg".into()),
                conversation_id: "c".into(),
                address: "foo/reviewer".into(),
                previous_address: "foo/1".into(),
            },
            SessionEvent::TabOrderChanged {
                workspace_path: "/x/foo".into(),
                project: "p".into(),
                workspace: "w".into(),
                revision: 1,
            },
            SessionEvent::HeartbeatStateChanged {
                workspace_path: "/x/foo".into(),
                project: "p".into(),
                agent: "a".into(),
                live: true,
            },
            SessionEvent::HeartbeatRosterChanged {
                workspace_path: "/x/foo".into(),
                project_id: "p".into(),
            },
            SessionEvent::ProjectsChanged {},
            SessionEvent::NotifyPrefsChanged {},
            SessionEvent::PersonPictureChanged { person: "anna".into(), image_hash: None },
            SessionEvent::ChatHistoryChanged {},
            SessionEvent::TokenUsageChanged {},
            SessionEvent::LlmAccountsChanged { tool: Some("claude".into()) },
            SessionEvent::LlmOutOfUsage {
                address: "sales".into(),
                workspace_id: "ws-1".into(),
                tool: "claude".into(),
                login: "Work Max".into(),
                resets_at: Some(1_795_095_000),
                switched_to: None,
                notice_id: "doc-1".into(),
            },
            SessionEvent::HeartbeatTurnedOff {
                workspace_id: "ws-1".into(),
                address: "sales".into(),
                name: "morning".into(),
                state: "disabled".into(),
                reason: "resume spawn failed".into(),
                failures: 5,
                paused_until: None,
                notice_id: Some("doc-1".into()),
            },
            SessionEvent::SubscriptionUsageChanged { tool: Some("claude".into()), account_id: None, source: "probe".into(), observed_at: None },
            SessionEvent::ZenChanged {},
            SessionEvent::ZenAgentsOrderChanged {},
            SessionEvent::SourcesChanged { rev: 1 },
            SessionEvent::GardenDataChanged { space: "data:board".into(), rev: 1 },
            SessionEvent::GrokbotsChanged { rev: 1, roster: true, agents: vec!["a".into()] },
            SessionEvent::HooksInstallFailed { failures: vec![] },
            SessionEvent::ActivityChanged {
                seq: 1,
                instance_id: "0123456789abcdef".into(),
                row: None,
                removed: Some("s".into()),
                turn_ended: None,
                workspace: None,
                workspaces: None,
            },
            SessionEvent::PresenceChanged { roster: vec![], colors: Default::default(), names: Default::default() },
            SessionEvent::OpenUrl { url: "https://example.com".into(), source: "shim".into() },
            SessionEvent::ProjectGroupsChanged { reason: "groups-changed".into(), group_id: None },
            SessionEvent::FeedbackChanged { reason: "created".into() },
            SessionEvent::ProductFeedbackStatus { id: "pf_0123456789012345678901".into(), state: "queued".into(), error: None },
            SessionEvent::AppApprovalsChanged { pending: 1 },
            SessionEvent::DocCoresChanged { cores: Default::default(), core: "markdown".into(), on: true, by: "Anna".into() },
            SessionEvent::BoardFileChanged { workspace: "/x/foo".into(), rel: "a.k5board".into(), hash: "sha256-0".into(), by: "agent:x".into() },
            SessionEvent::DocStructureChanged {
                project_id: "p".into(),
                workspace: Some("/x/foo".into()),
                rel: "art/poster.psd".into(),
                change: "index_ready".into(),
                version: Some(3),
                seq: None,
                thread: None,
            },
            SessionEvent::DocConflictCopy {
                project_id: "p".into(),
                workspace: "/x/foo".into(),
                rel: "notes.md".into(),
                current: 4,
                kept: 3,
                copy: Some(".k2/conflicts/notes (Ada's version).md".into()),
                text: "Someone saved over Ada's change to notes.md. Both are kept: .k2/conflicts/notes (Ada's version).md".into(),
            },
            SessionEvent::DocVersionChanged {
                project_id: "p".into(),
                workspace: "/x/foo".into(),
                rel: "models/house.obj".into(),
                version: 4,
                by: Some("person:owner".into()),
            },
            SessionEvent::TicketChanged {
                project_id: "p".into(),
                id: "t".into(),
                change: "created".into(),
                status: "waiting".into(),
                via: None,
                has_brief: false,
            },
            SessionEvent::MailChanged { reason: "send-decided".into() },
            SessionEvent::JobsChanged { workspace_path: "/x/foo".into(), project_id: "p".into() },
            SessionEvent::SewChanged { reason: "voice-installed".into() },
            SessionEvent::OrgChartChanged { revision: 3 },
            SessionEvent::DomainsChanged { reason: "status_changed".into(), apex: Some("example.com".into()) },
            SessionEvent::FederationPeersChanged {
                fingerprint: "ab".into(),
                reason: "address_changed".into(),
            },
            SessionEvent::RemoteSessionAccessDenied {
                principal_label: "owner".into(),
                reason: "off".into(),
                code: "NO_GRANT".into(),
                ts: 0,
            },
            SessionEvent::FsChanged { workspace_path: "/x/foo".into(), paths: vec!["/x/foo/a".into()] },
            SessionEvent::GitChanged {
                workspace_path: "/x/foo".into(),
                repo_root: "/x/foo".into(),
                rev: "n:1".into(),
            },
            SessionEvent::GitNotesChanged { workspace_path: "/x/foo".into() },
            SessionEvent::OpenChanges { workspace_path: "/x/foo".into() },
            SessionEvent::SimState { payload: Default::default() },
            SessionEvent::OpenMobile { payload: Default::default() },
            SessionEvent::SimHold { payload: Default::default() },
            SessionEvent::DesktopState { payload: Default::default() },
            SessionEvent::OpenDesktop { payload: Default::default() },
            SessionEvent::OpenDoc {
                person: "owner".into(),
                project_id: "p".into(),
                workspace: "/w".into(),
                rel: "plan.dxf".into(),
                by: "agent:p".into(),
                by_name: "p".into(),
                focus: false,
            },
            SessionEvent::RoomMembersChanged { room: None },
            SessionEvent::AppDeployed {
                app_id: "jobs".into(),
                service_id: "svc".into(),
                project_id: "p".into(),
                seed: None,
                deployment: None,
                deploy_kind: "rehost".into(),
            },
            SessionEvent::ThreadRead(read_frame("owner")),
            SessionEvent::ProjectRead(read_frame("owner")),
            SessionEvent::HomesChanged { person: "owner".into(), cursor: 3 },
            SessionEvent::HomesDeviceRemoved { person: "owner".into(), device_id: "d-1".into() },
            SessionEvent::StashChanged { person: "owner".into(), cursor: 4 },
            pair_code_paired("owner"),
            SessionEvent::VoiceRoomsChanged { rev: 1 },
            SessionEvent::FirstRunChanged { person: Some("owner".into()) },
            SessionEvent::AccessChanged { login: "gina".into() },
            SessionEvent::SuccessorChanged { person: None },
        ]
    }

    fn pair_code_paired(person: &str) -> SessionEvent {
        SessionEvent::PairCodeChanged {
            person: person.into(),
            code_id: "pc_0123456789abcdef01234567".into(),
            state: "paired".into(),
            user: "rosita".into(),
            device_name: Some("iPhone".into()),
            session_id: Some("sess-1".into()),
        }
    }

    /// 0.46.6 pair success: the frame's wire shape (the desktop and
    /// Companion contract) and its routing: only the minter's person gets
    /// it; the person key never rides the wire.
    #[test]
    fn pair_code_frames_are_person_scoped_and_keep_their_wire_shape() {
        let ev = pair_code_paired("gina");
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).expect("ser")).expect("json");
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "pair_code_changed",
                "codeId": "pc_0123456789abcdef01234567",
                "state": "paired",
                "user": "rosita",
                "deviceName": "iPhone",
                "sessionId": "sess-1",
            })
        );
        assert!(person_may_see(&ev, Some("gina")));
        assert!(!person_may_see(&ev, Some("owner")), "another person's socket");
        assert!(!person_may_see(&ev, None), "an unresolved socket gets no person frames");
        assert_eq!(event_scope_path(&ev), None, "app-level by path");
    }

    fn read_frame(person: &str) -> crate::session_events::ReadFrame {
        crate::session_events::ReadFrame {
            person: person.into(),
            id: "conv-1".into(),
            project_id: Some("p-1".into()),
            seq: 3,
            last_read_seq: 3,
            last_seq: 5,
            unread: 2,
            waiting: 1,
            muted: false,
            muted_until: None,
            total: 3,
            waiting_total: 1,
        }
    }

    /// `access_changed` (K2 Companion): the very frame `me.events` sends an
    /// App pass, and only the login it names hears it. The owner token, a
    /// second login and an unresolved socket hear nothing. It is scoped by
    /// login, not person: the owner token doesn't hear its linked login's.
    #[test]
    fn access_changed_reaches_only_its_own_login_with_the_me_events_shape() {
        let ev = SessionEvent::AccessChanged { login: "gina".into() };
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).expect("ser")).expect("json");
        assert_eq!(json, serde_json::json!({ "kind": "access_changed" }), "the login never rides the wire");
        assert_eq!(ev.kind_name(), "access_changed");
        assert!(login_may_see(&ev, Some("gina")));
        assert!(!login_may_see(&ev, Some("bob")), "another login's socket");
        assert!(!login_may_see(&ev, None), "the owner token and an unresolved socket");
        assert_eq!(ev.person(), None, "scoped by login, not by person");
        let app = SessionEvent::ProjectsChanged {};
        assert!(login_may_see(&app, None) && login_may_see(&app, Some("gina")), "other kinds are untouched");
        let homes = SessionEvent::HomesChanged { person: "gina".into(), cursor: 1 };
        assert!(login_may_see(&homes, Some("bob")), "person frames keep their own rule");
    }

    /// `socket_login`: a Connect login is its username; the owner token and
    /// an unresolved credential are no login.
    #[test]
    fn socket_login_is_a_connect_login_only() {
        use crate::presence::PresenceIdentity;
        use k2_core::connect_users::Role;
        let gina = PresenceIdentity::ConnectUser { username: "gina".into(), role: Role::Member };
        assert_eq!(socket_login(Some(&gina)).as_deref(), Some("gina"));
        assert_eq!(socket_login(Some(&PresenceIdentity::Owner)), None);
        assert_eq!(socket_login(None), None);
    }

    /// thread-read-v1: a read frame's wire shape (the phone contract) and
    /// its routing: only the socket of the same person gets it.
    #[test]
    fn read_frames_are_person_scoped_and_keep_their_wire_shape() {
        let ev = SessionEvent::ThreadRead(read_frame("gina"));
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).expect("ser")).expect("json");
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "thread_read",
                "id": "conv-1",
                "projectId": "p-1",
                "seq": 3,
                "lastReadSeq": 3,
                "lastSeq": 5,
                "unread": 2,
                "waiting": 1,
                "muted": false,
                "total": 3,
                "waitingTotal": 1,
            }),
            "the person never rides the wire"
        );
        assert!(person_may_see(&ev, Some("gina")));
        assert!(!person_may_see(&ev, Some("owner")), "another person's socket");
        assert!(!person_may_see(&ev, None), "an unresolved socket gets no person frames");
        let app = SessionEvent::ProjectsChanged {};
        assert!(person_may_see(&app, None) && person_may_see(&app, Some("gina")), "other kinds are untouched");
    }

    /// stash-sync-v1: `stash_changed`'s wire shape (the phone contract) and
    /// its routing: only that person's sockets, no person key on the wire.
    #[test]
    fn stash_frame_is_person_scoped_and_keeps_its_wire_shape() {
        let ev = SessionEvent::StashChanged { person: "gina".into(), cursor: 9 };
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).expect("ser")).expect("json");
        assert_eq!(json, serde_json::json!({ "kind": "stash_changed", "cursor": 9 }));
        assert_eq!(ev.kind_name(), "stash_changed");
        assert!(person_may_see(&ev, Some("gina")));
        assert!(!person_may_see(&ev, Some("owner")), "another person's socket");
        assert!(!person_may_see(&ev, None), "an unresolved socket gets no person frames");
        assert_eq!(event_scope_path(&ev), None, "app-level by path");
    }

    /// prd-setup-checklist-v1: `first_run_changed` carries nothing on the
    /// wire; with a person only that person's sockets get it, without one
    /// every socket does.
    #[test]
    fn first_run_frame_is_person_scoped_when_it_names_a_person() {
        let ev = SessionEvent::FirstRunChanged { person: Some("gina".into()) };
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).expect("ser")).expect("json");
        assert_eq!(json, serde_json::json!({ "kind": "first_run_changed" }));
        assert_eq!(ev.kind_name(), "first_run_changed");
        assert!(person_may_see(&ev, Some("gina")));
        assert!(!person_may_see(&ev, Some("owner")), "another person's socket");
        assert!(!person_may_see(&ev, None), "an unresolved socket gets no person frames");
        assert_eq!(event_scope_path(&ev), None, "app-level by path");
        let all = SessionEvent::FirstRunChanged { person: None };
        assert_eq!(serde_json::to_value(&all).expect("json"), serde_json::json!({ "kind": "first_run_changed" }));
        assert!(person_may_see(&all, Some("gina")) && person_may_see(&all, None), "no person: every socket");
    }

    /// homes-sync-v1: the Homes frames' wire shape (the phone contract) and
    /// their routing: only a socket of the same person gets them, and the
    /// person key never rides the wire.
    #[test]
    fn homes_frames_are_person_scoped_and_keep_their_wire_shape() {
        let ev = SessionEvent::HomesChanged { person: "gina".into(), cursor: 7 };
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&ev).expect("ser")).expect("json");
        assert_eq!(json, serde_json::json!({ "kind": "homes_changed", "cursor": 7 }));
        let rm = SessionEvent::HomesDeviceRemoved { person: "owner".into(), device_id: "d-1".into() };
        let json: serde_json::Value = serde_json::from_str(&serde_json::to_string(&rm).expect("ser")).expect("json");
        assert_eq!(json, serde_json::json!({ "kind": "homes_device_removed", "deviceId": "d-1" }));
        assert!(person_may_see(&ev, Some("gina")));
        assert!(!person_may_see(&ev, Some("owner")), "another person's socket");
        assert!(!person_may_see(&ev, None), "an unresolved socket gets no person frames");
        assert!(person_may_see(&rm, Some("owner")) && !person_may_see(&rm, Some("gina")));
        assert_eq!(event_scope_path(&ev), None, "app-level by path");
        let app = SessionEvent::ProjectsChanged {};
        assert!(person_may_see(&app, None) && person_may_see(&app, Some("gina")), "other kinds are untouched");
    }

    /// `SessionAdded` → `session_added` (serde's `rename_all = "snake_case"`).
    fn snake_case(name: &str) -> String {
        let mut out = String::new();
        for (i, ch) in name.chars().enumerate() {
            if ch.is_ascii_uppercase() {
                if i > 0 {
                    out.push('_');
                }
                out.push(ch.to_ascii_lowercase());
            } else {
                out.push(ch);
            }
        }
        out
    }

    /// Variant names declared in `pub enum SessionEvent { … }`, read from
    /// the source: a line indented exactly four spaces that starts with an
    /// upper-case identifier.
    fn declared_variant_kinds() -> std::collections::BTreeSet<String> {
        let start = SESSION_EVENTS_SRC
            .find("pub enum SessionEvent {")
            .expect("session_events.rs declares `pub enum SessionEvent {`");
        let body = &SESSION_EVENTS_SRC[start..];
        let mut out = std::collections::BTreeSet::new();
        for line in body.lines().skip(1) {
            if line == "}" {
                break;
            }
            let Some(rest) = line.strip_prefix("    ") else { continue };
            if rest.starts_with(' ') {
                continue;
            }
            let ident: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if ident.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                out.insert(snake_case(&ident));
            }
        }
        assert!(!out.is_empty(), "found no SessionEvent variants in session_events.rs");
        out
    }

    #[test]
    fn session_event_kinds_match_shared_registry() {
        let registry: std::collections::BTreeMap<String, String> =
            serde_json::from_str(REGISTRY_JSON).expect("session-event-kinds.json is a flat object");

        // The handshake frame is the one non-variant kind.
        assert_eq!(
            registry.get(HELLO_KIND).map(String::as_str),
            Some("handshake"),
            "the registry lists `{HELLO_KIND}` as `handshake`"
        );
        for (kind, class) in &registry {
            assert!(
                matches!(class.as_str(), "app" | "workspace" | "handshake" | "inbox" | "viewing"),
                "{kind}: unknown class {class:?}"
            );
            if kind != HELLO_KIND {
                assert_ne!(class, "handshake", "{kind}: only `hello` is a handshake");
            }
        }

        // 0. inbox-stream-v1: the `inbox` class is exactly the frames the
        //    phone inbox stream sends (only after a subscribe message).
        let inbox: std::collections::BTreeSet<&str> =
            registry.iter().filter(|(_, c)| c.as_str() == "inbox").map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            inbox,
            crate::inbox_stream::INBOX_KINDS.iter().copied().collect(),
            "the registry's `inbox` kinds are inbox_stream::INBOX_KINDS"
        );
        // hub-viewing-v1: the `viewing` class is exactly the frames a
        // `{"t":"viewing",…}` message adds (the viewed chat's Thread frames
        // are the inbox kinds above).
        let viewing: std::collections::BTreeSet<&str> =
            registry.iter().filter(|(_, c)| c.as_str() == "viewing").map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            viewing,
            crate::hub_viewing::VIEWING_KINDS.iter().copied().collect(),
            "the registry's `viewing` kinds are hub_viewing::VIEWING_KINDS"
        );

        // 1. Every variant in the source is in the registry, and nothing
        //    else is. A new daemon kind fails here until the registry, and
        //    through it the client, knows it.
        let declared = declared_variant_kinds();
        let registered: std::collections::BTreeSet<String> = registry
            .iter()
            .filter(|(k, c)| k.as_str() != HELLO_KIND && c.as_str() != "inbox" && c.as_str() != "viewing")
            .map(|(k, _)| k.clone())
            .collect();
        for k in inbox.iter().chain(viewing.iter()) {
            assert!(!declared.contains(*k), "{k}: a stream frame kind must not also be a SessionEvent");
        }
        assert_eq!(
            declared, registered,
            "SessionEvent variants and src/shared/session-event-kinds.json differ \
             (add the new kind to the registry, then route or ignore it in \
             src/renderer/stores/session-event-kinds.ts)"
        );

        // 2. The samples cover every variant, and each sample's serde tag
        //    is its `kind_name()`.
        let samples = one_of_every_variant();
        let mut sampled = std::collections::BTreeSet::new();
        for ev in &samples {
            let json: serde_json::Value =
                serde_json::from_str(&serde_json::to_string(ev).expect("serialize")).expect("parse");
            assert_eq!(json["kind"], ev.kind_name(), "serde tag vs kind_name(): {json}");
            assert!(sampled.insert(ev.kind_name().to_string()), "duplicate sample {}", ev.kind_name());
        }
        assert_eq!(sampled, declared, "one sample per variant");

        // 3. The class matches the daemon's routing: an `app` kind reaches
        //    an unrelated `?path=`, a `workspace` kind does not.
        for ev in &samples {
            let kind = ev.kind_name();
            let class = registry[kind].as_str();
            let scoped = event_scope_path(ev).is_some();
            match class {
                "app" => {
                    assert!(!scoped, "{kind}: registry says app, routing scopes it");
                    assert!(event_matches_workspace(ev, "/totally/unrelated"), "{kind}: app must reach any path");
                }
                "workspace" => {
                    assert!(scoped, "{kind}: registry says workspace, routing is app-level");
                    assert!(
                        !event_matches_workspace(ev, "/totally/unrelated"),
                        "{kind}: workspace kind must not reach an unrelated path"
                    );
                    assert!(event_matches_workspace(ev, "/x/foo"), "{kind}: workspace kind reaches its own path");
                }
                other => panic!("{kind}: class {other} for a SessionEvent"),
            }
        }
    }
}

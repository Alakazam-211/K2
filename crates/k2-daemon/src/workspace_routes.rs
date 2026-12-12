//! Daemon-side `/cli/workspace/*` + `/cli/checkin` route handlers
//! (task #578 extraction).
//!
//! These were inline arms in `cli::dispatch`. They cover workspace
//! lifecycle (create / open / cleanup / remove), the pinned-chat
//! session resolvers, the agent display-name read/write pair, the
//! canonical-session ensurance route, workspace token resolution, the
//! live `msg` delivery endpoint, and the aggregated agent check-in.
//!
//! Behavior is byte-for-byte preserved; only the code location moved.
//! Shared param/respond helpers live in `crate::cli`.

use std::collections::HashMap;

use crate::cli::{
    agents_md_wanted, fanout_wanted, need_project, opt_param, seed_wiki_wanted, str_param,
};
use crate::cli_response::CliResponse;
use k2_core::brand::CLI_NAME;

/// Workspace-domain GET dispatch. Returns `Some(resp)` for a handled
/// path, `None` if the path isn't a workspace-domain route.
pub fn dispatch(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    let resp = match path {
        // ── Aggregated agent check-in ───────────────────────────────
        "/cli/checkin" => match need_project(params) {
            Ok(p) => {
                let agent = str_param(params, "agent");
                match k2_core::workspace::checkin::checkin(&p, &agent) {
                    Ok(body) => CliResponse::ok_json(body),
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },

        // ── Workspace lifecycle ─────────────────────────────────────
        "/cli/workspace/create" => {
            let target = str_param(params, "path");
            let seed_wiki = seed_wiki_wanted(params);
            let seed_agents_md = agents_md_wanted(params);
            let fanout = fanout_wanted(params);
            match k2_core::workspace::lifecycle::create_workspace_ex(
                &target,
                seed_wiki,
                seed_agents_md,
                fanout,
            ) {
                Ok(body) => {
                    // 0.39.45 (GH #18/#26): broadcast so every client
                    // re-fetches its project list — CLI-created
                    // workspaces used to stay invisible until a manual
                    // window reload.
                    let _ = crate::session_events::emit(
                        crate::session_events::SessionEvent::ProjectsChanged {},
                    );
                    crate::fs_live::resync_watches();
                    crate::charter_compose_watch::resync_watches();
                    CliResponse::ok_json(body)
                }
                Err(e) => CliResponse::bad_request(e),
            }
        }
        "/cli/workspace/open" => {
            let target = str_param(params, "path");
            let seed_wiki = seed_wiki_wanted(params);
            let seed_agents_md = agents_md_wanted(params);
            let fanout = fanout_wanted(params);
            match k2_core::workspace::lifecycle::open_workspace_ex(
                &target,
                seed_wiki,
                seed_agents_md,
                fanout,
            ) {
                Ok(body) => {
                    crate::fs_live::resync_watches();
                    crate::charter_compose_watch::resync_watches();
                    CliResponse::ok_json(body)
                }
                Err(e) => CliResponse::bad_request(e),
            }
        }
        "/cli/workspace/cleanup" => {
            match k2_core::workspace::lifecycle::cleanup_stale_workspaces() {
                Ok(body) => CliResponse::ok_json(body),
                Err(e) => CliResponse::bad_request(e),
            }
        }

        // 0.37.5: resolve the resume-chat launch args for a thin
        // client opening / refreshing a workspace's pinned chat tab.
        // Returns the canonical `claude` command + args, either:
        //   - `claude --resume <id>` when workspace_sessions.session_id
        //     points at an on-disk JSONL (continues the existing
        //     conversation), or
        //   - `claude --session-id <new>` after pre-allocating a fresh
        //     UUID and persisting it to SQL (next refresh resumes).
        //
        // Daemon-first: every thin client (Tauri pinned tab, mobile
        // companion, future MCP, CLI) hits this route. No client
        // duplicates the SQL lookup + JSONL existence check + fresh
        // pre-allocate logic — it lives in `k2_core::workspace::resume_chat`
        // and is callable purely.
        "/cli/workspace/resume-chat-args" => match need_project(params) {
            Ok(p) => match k2_core::workspace::resume_chat::resolve_resume_chat_args(&p) {
                Ok(out) => CliResponse::ok_json(out.to_json().to_string()),
                Err(e) => CliResponse::bad_request(e),
            },
            Err(r) => r,
        },

        // 0.37.12 — set the pinned chat tab's canonical Claude session
        // id for a workspace. Powers AgentChatPane's chat-history
        // dropdown (escape hatch for orphaned/deleted sessions).
        // After this returns, the renderer is expected to refresh
        // the pinned chat (close v2 session by canonical agent_name,
        // re-mount AgentChatPane) so the live PTY swaps.
        //
        // Query params:
        //   project=<workspace-path>
        //   session_id=<conversation-uuid-to-set>
        //   provider=<harness>   (OPTIONAL, Slice 3 — the provider that
        //     owns the picked session, e.g. "claude"/"grok"/"pi". When
        //     present it's persisted to workspace_sessions.harness
        //     alongside the id so the resume resolver picks the right
        //     ProviderResume adapter. Absent = keep the existing
        //     harness — backward compatible; the renderer only starts
        //     sending it in Slice 4.)
        "/cli/workspace/set-chat-session" => match need_project(params) {
            Ok(p) => {
                let session_id = str_param(params, "session_id");
                if session_id.is_empty() {
                    return Some(CliResponse::bad_request("Missing session_id parameter"));
                }
                let provider = opt_param(params, "provider");
                // Steward M1: a provider picked here chooses the preset; an
                // agent's pick is recorded first, or refused.
                let by_agent = crate::agent_runtime_choice::by_agent_now();
                let choice_ws = if provider.is_some() { crate::agent_runtime_choice::id_of_path(&p) } else { None };
                if let Some(id) = choice_ws.as_deref() {
                    if let Err(e) = crate::agent_runtime_choice::mark_before(id, by_agent) {
                        return Some(crate::agent_runtime_choice::not_recorded(&e));
                    }
                }
                // 0.46.14: which Thread the main chat shows after the pick
                // (`keep_main` / `adopt_sidecar`); absent = the pin alone.
                let thread = match crate::workspace_sessions_routes::parse_main_thread(
                    params.get("thread").map(String::as_str),
                ) {
                    Ok(t) => t,
                    Err(e) => return Some(CliResponse::bad_request(e.hint)),
                };
                let db = k2_core::db::shared();
                let conn = db.lock();
                let project_id = match k2_core::workspace::agent_identity::resolve_project_id(&conn, &p) {
                    Some(pid) => pid,
                    None => return Some(CliResponse::bad_request(
                        format!("project not registered: {p}"),
                    )),
                };
                if let Some(choice) = thread {
                    let switch = k2_core::workspace::resume_chat::repin_main_chat(
                        &conn,
                        &project_id,
                        &session_id,
                        provider.as_deref(),
                        choice,
                    );
                    drop(conn);
                    return Some(match switch {
                        Ok(s) => {
                            if let Some(id) = choice_ws.as_deref() {
                                crate::agent_runtime_choice::clear_after(id, by_agent);
                            }
                            crate::workspace_sessions_routes::announce_main_thread_switch(&s);
                            CliResponse::ok_json(
                                serde_json::json!({
                                    "success": true,
                                    "projectId": project_id,
                                    "sessionId": session_id,
                                    "provider": provider,
                                    "rowsUpdated": 1,
                                    "thread": crate::workspace_sessions_routes::main_thread_json(&s),
                                })
                                .to_string(),
                            )
                        }
                        Err(e) => CliResponse::bad_request(format!("update failed: {e}")),
                    });
                }
                let update = match provider.as_deref() {
                    Some(prov) => k2_core::db::schema::WorkspaceSession::update_session_id_and_harness(
                        &conn, &project_id, &session_id, prov,
                    ),
                    None => k2_core::db::schema::WorkspaceSession::update_session_id(
                        &conn, &project_id, &session_id,
                    ),
                };
                drop(conn);
                if update.is_ok() {
                    if let Some(id) = choice_ws.as_deref() {
                        crate::agent_runtime_choice::clear_after(id, by_agent);
                    }
                }
                match update {
                    Ok(rows) => CliResponse::ok_json(
                        serde_json::json!({
                            "success": true,
                            "projectId": project_id,
                            "sessionId": session_id,
                            "provider": provider,
                            "rowsUpdated": rows,
                        }).to_string(),
                    ),
                    Err(e) => CliResponse::bad_request(format!("update failed: {e}")),
                }
            }
            Err(r) => r,
        },

        // 0.37.4: read the workspace's primary-agent display name.
        // Reads `.k2/agent/AGENT.md` frontmatter — first
        // `display_name:` (the user-editable label), then `name:`
        // (the technical agent name), then `projects.name`. Total —
        // always returns a string. Mtime-cached, so render-path
        // callers can hit this freely.
        // An agent passport reads its own workspace's only
        // (workspace_profile_route).
        "/cli/workspace/agent-display-name" => match crate::workspace_profile_route::other_workspace_refusal(params)
            .map_or_else(|| need_project(params), Err)
        {
            Ok(p) => {
                let handle = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    k2_core::workspace::handle::project_handle_for_path(&conn, &p)
                        .unwrap_or_default()
                };
                CliResponse::ok_json(
                    serde_json::json!({
                        "display_name": k2_core::workspace::display::agent_display_name(&p),
                        "handle": handle,
                    })
                    .to_string(),
                )
            }
            Err(r) => r,
        },

        "/cli/workspace/handle" => match need_project(params) {
            Ok(p) => {
                let handle = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    k2_core::workspace::handle::project_handle_for_path(&conn, &p)
                        .unwrap_or_default()
                };
                CliResponse::ok_json(serde_json::json!({ "handle": handle }).to_string())
            }
            Err(r) => r,
        },

        // 0.37.4: write the workspace's primary-agent display name.
        // Atomically rewrites AGENT.md frontmatter `display_name:`,
        // creating the file with a stub frontmatter if absent. Does
        // NOT touch the technical agent name (`name:` field), the
        // `v2_session_map` keys, or `workspace_sessions.terminal_id`
        // — those stay stable so live PTYs aren't dropped. Emits
        // `SyncProjects` so subscribed renderer surfaces re-fetch.
        //
        // Phase B: also updates the live canonical session's label
        // (if one exists) so the change propagates to subscribed
        // tabs in real time without a renderer round-trip — the
        // canonical session was spawned with `LabelSource::Locked`,
        // so PTY title events can't undo this.
        "/cli/workspace/set-agent-display-name" => match need_project(params) {
            Ok(p) => {
                let new_name = str_param(params, "name");
                if new_name.is_empty() {
                    return Some(CliResponse::bad_request("Missing name"));
                }
                // A8 / CA18: an old `k2 agent hire` sends the persona file
                // name. `error` stays a string for older CLI parsers.
                if k2_core::workspace::display::is_persona_file_name(&new_name) {
                    return Some(CliResponse {
                        status: "400 Bad Request",
                        content_type: "application/json",
                        body: serde_json::json!({
                            "error": k2_core::workspace::display::PERSONA_FILE_NAME_HINT,
                            "code": "bad_usage",
                            "hint": k2_core::workspace::display::PERSONA_FILE_NAME_HINT,
                        })
                        .to_string(),
                    });
                }
                match apply_agent_display_name(&p, &new_name) {
                    Ok(()) => {
                        CliResponse::ok_json(
                            serde_json::json!({
                                "success": true,
                                "display_name": new_name,
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },

        // 0.37.2: explicit caller-driven canonical-session ensurance.
        // Replaces the SMS-bridge `agents launch <name>` workaround
        // — semantically correct, returns the canonical IDs the
        // caller can use for follow-up inject/wake. Idempotent: if
        // canonical session is already alive, returns reused=true
        // with the existing IDs. See `canonical_session.rs` module
        // doc for the full flow + the race it solves.
        "/cli/workspace/ensure-canonical-session" => match need_project(params) {
            Ok(p) => match crate::canonical_session::ensure_canonical_session(&p) {
                Ok(out) => {
                    crate::active_reaper::note_workspace_need(&out.project_id);
                    CliResponse::ok_json(
                        serde_json::json!({
                            "success": true,
                            "session_id": out.session_id,
                            "agent": out.agent_name,
                            "project_id": out.project_id,
                            "reused": out.reused,
                            "pending_drained": out.pending_drained,
                        })
                        .to_string(),
                    )
                }
                // Folder trust (SS11): held/denied → 409 (a spawn route).
                Err(e) => crate::folder_trust::refusal_response(&e).unwrap_or_else(|| CliResponse::bad_request(e)),
            },
            Err(r) => r,
        },

        // 0.37.0 simplified messaging — `k2so msg <workspace> "text"`.
        // Resolves a workspace token (name | absolute path | UUID) to
        // the canonical project path. Used by the CLI to detect whether
        // a `msg` first-arg is a workspace (new flow) or an agent name
        // (legacy flow + deprecation warning).
        // Sidecar identity — `k2 whoami`. GET-only; POST 405s at the
        // dispatcher / cell-server method gate.
        "/cli/whoami" => crate::cell_identity::handle_whoami(params),
        "/cli/workspace/resolve" => {
            // Param name: `q` (query). Avoids collision with the auth
            // token URL param (`token=<auth>`) the cli_request helper
            // injects on every call.
            let q = str_param(params, "q");
            if q.is_empty() {
                return Some(CliResponse::bad_request("Missing q (workspace name | path | UUID)"));
            }
            match crate::workspace_msg::resolve_workspace_detailed(&q) {
                crate::workspace_msg::WorkspaceResolve::Found(path) => CliResponse::ok_json(
                    serde_json::json!({ "path": path }).to_string(),
                ),
                crate::workspace_msg::WorkspaceResolve::Ambiguous { handles } => {
                    CliResponse::bad_request(format!(
                        "AMBIG: workspace '{q}' matches more than one project (handles: {})",
                        handles.join(", ")
                    ))
                }
                crate::workspace_msg::WorkspaceResolve::Retired { handle } => {
                    CliResponse::bad_request(format!(
                        "workspace not found: {q}. {}",
                        k2_core::workspace::handle::retired_handle_message(&handle)
                    ))
                }
                crate::workspace_msg::WorkspaceResolve::Miss => {
                    CliResponse::bad_request(format!("workspace not found: {q}"))
                }
            }
        }
        // 0.38.6: `k2so msg <workspace>` is strictly live-or-fail.
        // The endpoint accepts a workspace token (name | path | UUID),
        // the message text, and a `from` sender identity (auto-derived
        // by the CLI from the sender's workspace; defaults to "external"
        // if empty). Returns the canonical [`MsgResponse`] JSON shape.
        //
        // The pre-0.38.6 `delivery=inbox` branch is retired — `msg`
        // never silently writes to inbox now. Callers that want queued
        // delivery use `k2 msg --inbox-wake|--inbox-silent`
        // (separate endpoint, /cli/inbox/deliver).
        // 0.46.15: one delivery per `idempotency_key` (crate::send_once).
        "/cli/workspace/msg" => crate::send_once::once("/cli/workspace/msg", params, "owner", || handle_workspace_msg(params)),
        "/cli/workspace/remove" => {
            // Teardown modes (keep_current / restore_original) still
            // live in src-tauri because they depend on
            // HARNESS_WORKSPACE_FILES + find_latest_archive. The
            // daemon serves the DB-only path; callers that pass a
            // `mode` get a 400 telling them to run from the Tauri
            // app until that helper is migrated.
            if params.contains_key("mode") {
                return Some(CliResponse::bad_request(
                    "Workspace teardown modes (keep_current/restore_original) must be run from the Tauri app — daemon serves DB-only remove.",
                ));
            }
            let target = str_param(params, "path");
            // Projects V1 §4.5 — the PoC removal guard: refuse to
            // deregister a workspace that is the Point of Contact of
            // any project group until a successor is named. This is
            // the `k2 workspace remove` path.
            let project_id = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::workspace::agent_identity::resolve_project_id(&conn, &target)
            };
            if let Some(project_id) = project_id.as_deref() {
                let display = k2_core::workspace::display::agent_display_name(&target);
                if let Some(resp) =
                    crate::project_group_routes::poc_removal_block(project_id, &display)
                {
                    return Some(resp);
                }
                // Q8: never under the workspace's Apps (hand over /
                // uninstall / park first: `k2 app release`).
                if let Some(resp) = crate::apps::ownership::removal_block(project_id, &display) {
                    return Some(resp);
                }
                // GH #66: stop the workspace's sessions before the row goes.
                if let Err(e) = crate::v2_session_map::stop_workspace_sessions(project_id, &target)
                {
                    return Some(CliResponse::internal_error(format!(
                        "stopping workspace sessions: {e}"
                    )));
                }
            }
            match k2_core::workspace::lifecycle::remove_workspace_db_only(&target) {
                Ok(body) => CliResponse::ok_json(body),
                Err(e) => CliResponse::bad_request(e),
            }
        }

        // 0.40.24 S2 — `/cli/workspace/set` is POST-only (it mutates
        // the projects row). A GET landing here via the read dispatch
        // chain gets an explicit 405 instead of a confusing 404 — the
        // `feedback_post_only_route_guards` house rule.
        "/cli/workspace/set" => CliResponse::method_not_allowed(),
        "/cli/workspace/set-handle" => CliResponse::method_not_allowed(),

        // P13: ops one-shot wrapping P1 for every projects.path row.
        "/cli/trust-folders" => {
            let n = k2_core::cli_folder_trust::trust_all_registered_projects();
            CliResponse::ok_json(serde_json::json!({ "ok": true, "granted": n }).to_string())
        }

        _ => return None,
    };
    Some(resp)
}

/// The text `/cli/workspace/msg` delivers: known vault values redacted, and
/// a wake pointer's title made one line
/// ([`k2_core::inbox::clean_wake_pointer`]), whoever built the pointer.
fn msg_text(params: &HashMap<String, String>) -> String {
    k2_core::inbox::clean_wake_pointer(&k2_core::redaction::redact(&str_param(params, "text")))
}

/// `POST /cli/workspace/msg` (`k2 msg <workspace> "text"`), behind
/// [`crate::send_once::once`] in [`dispatch`].
fn handle_workspace_msg(params: &HashMap<String, String>) -> CliResponse {
    let workspace = str_param(params, "workspace");
    // H14 (prd-agent-secret-handoff-v1) backstop: a known vault
    // value (8+ characters) pasted into `k2 msg` never reaches the
    // recipient's PTY, transcript or Chatter. `k2 vault send` is the
    // way to hand a secret over.
    let text = msg_text(params);
    // C2: display `from` may be free-text for humans, but PEER
    // IDENTITY is the stamped principal (or owner bypass) — never
    // free-text `--from` as the gate subject.
    let from = opt_param(params, "from").unwrap_or_default();
    // 0.39.25: optional slash-command prepended at the very front
    // of the delivered payload (before the `[from <name>]`
    // prefix). Empty/absent → unchanged delivery. An older CLI
    // simply never sends this param.
    let command = opt_param(params, "command").unwrap_or_default();
    // 0.46.3: the sender's one-line summary (`k2 msg --summary`).
    // Kept on the Chatter line for people; never injected.
    let summary = opt_param(params, "summary")
        .and_then(|s| k2_core::overlay::summary::clean_sender_summary(&s));
    let via = opt_param(params, "via").unwrap_or_else(|| "msg".to_string());
    let via = match via.as_str() {
        "talk" | "inbox" | "v1" | "msg" => via,
        _ => "msg".to_string(),
    };
    // Issue #9 — wake gating. `wake=true` auto-wakes a dormant
    // canonical session (resume/spawn → wait READY → deliver).
    // DEFAULT ON: this preserves the LEGACY wake-on-message UX
    // (PRD D7 — bare `k2 msg`, party→agent companion sends, and
    // agent→agent pings all wake a sleeping canonical session) and
    // matches the rule that msg should wake. Callers
    // opt OUT explicitly with `wake=false` (`k2 msg --no-wake`).
    // The state machine still distinguishes no-agent (never spawns)
    // from dormant (wakes) — the #9 fix is the disambiguation, not
    // the removal of auto-wake.
    let wake = opt_param(params, "wake")
        .map(|v| matches!(v.as_str(), "1" | "true" | "yes"))
        .unwrap_or(true);
    // Optional per-call ceiling for the post-wake readiness wait.
    let wake_timeout = opt_param(params, "wake_timeout")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(std::time::Duration::from_secs)
        .unwrap_or(crate::workspace_msg::DEFAULT_WAKE_TIMEOUT);
    // prd-workspace-sessions-cli-v1 WS-M2: `k2 msg --session <id>`
    // names a conversation by id (a unique prefix, or an address).
    // Whoever holds it gets the message as today; a past-only one is
    // reopened with the message as its first turn.
    let session = opt_param(params, "session").filter(|s| !s.trim().is_empty());
    if workspace.is_empty() && session.is_none() {
        return CliResponse::bad_request("Missing workspace");
    }
    if text.is_empty() {
        return CliResponse::bad_request("Missing text");
    }
    let workspace = match session.as_deref() {
        Some(token) => match crate::workspace_sessions_routes::msg_session(
            params, token, &text, &from, &command, wake,
        ) {
            crate::workspace_sessions_routes::SessionTarget::Deliver(addr) => addr,
            crate::workspace_sessions_routes::SessionTarget::Done(r) => return r,
        },
        None => workspace,
    };
    // WS-M5: a session never messages itself.
    if let Some(r) = crate::workspace_sessions_routes::self_message_refusal(params, &workspace) {
        return r;
    }
    // C2: scoped principal → require local connection to target.
    // Owner ambient (no principal) bypasses (Phase 2 residual).
    let principal = crate::caller_workspace::principal_from_params(params);
    match crate::comms::gate_cross_workspace(principal.as_ref(), &workspace) {
        Ok(()) => {}
        Err(Some(resp)) => return resp,
        Err(None) => {
            // Unknown target — fall through to deliver_live's
            // workspace_not_found reason/hint (stable shape).
        }
    }
    // S7 (HT15): every live delivery is recorded with the
    // credential-derived sender and carries its id in the prefix
    // (`[from x · m_…]`); `k2 msg who <id>` reads it back.
    let sender = match principal.as_ref() {
        Some(p) => crate::hire_routes::Sender {
            workspace_id: Some(p.workspace_uuid.clone()),
            via: "passport",
            actor: crate::routes::http::agent_actor_label(p),
            on_behalf_of: None,
        },
        // A Connect login (Owner, Admin or Member) is `user:<name>`; the
        // owner token, and a door that does not say who called, as before.
        None => crate::hire_routes::Sender {
            workspace_id: None,
            via: "owner",
            actor: match crate::workspace_sessions_routes::msg_caller(params) {
                crate::sidecar_routes::Caller::Login { username } => format!("user:{username}"),
                _ => "owner-token".into(),
            },
            on_behalf_of: None,
        },
    };
    // Chatter shows the owner's name for the owner's default sender only
    // when the owner sent it; anyone else is who its credential says.
    let msg_sender = crate::overlay_routes::sender::MsgSender::of(params);
    let (resp, delivery) = crate::hire_routes::deliver_recorded_with_summary(
        &workspace, &text, &from, &command, wake, wake_timeout, &via, &sender,
        summary.as_deref(), msg_sender.chatter(&from),
    );
    let mut body = serde_json::to_value(&resp)
        .unwrap_or_else(|_| serde_json::json!({ "success": false }));
    if let Some(id) = delivery {
        body["deliveryId"] = serde_json::json!(id);
    }
    CliResponse::ok_json(body.to_string())
}

// ── 0.40.24 S2 — the settings plane's write door ─────────────────────
//
// `POST /cli/workspace/set` — multi-field per-workspace settings write
// wrapping `k2_core::workspace::settings::update_project_setting`'s
// allowlist. This is the DB half of the "two doors" decision in
// `prd-agent-cli-0.40.24.md` §2.5: DB settings go through here
// (validated allowlist, loud errors); the persona/charter file goes
// through `/cli/agents/save-agent-md`. Powers `k2 agent set`.

/// `POST /cli/workspace/set` body. `project` accepts a workspace NAME,
/// absolute path, or project UUID (resolved via
/// [`crate::workspace_msg::resolve_workspace`]); `fields` maps
/// allowlisted `projects` column names to their new values.
#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct WorkspaceSetBody {
    project: String,
    fields: serde_json::Map<String, serde_json::Value>,
}

/// Shared 404 shape for agent/workspace addressing misses — a stable
/// `not_found` code plus a did-you-mean hint so the CLI can exit 4 with
/// the contract's `{error:{code, hint}}` stderr JSON.
///
/// 0.46.6 (a `<name>-manager` agent on 0.46.5: "no agent/workspace named
/// '<name>-manager' — did you mean '<name>-manager'?"): callers collapse
/// every unresolved token to this 404, but the resolver can fail for
/// reasons a name-similarity guess can't see. The token is resolved again
/// here to say which:
/// - more than one workspace answers to it (two with that name or folder
///   name): `409 ambiguous`, naming each one's handle and path;
/// - it is a retired handle (0159: a removed workspace had it; handles are
///   never reused, and that check runs before the display-name and folder
///   fallbacks): `404 not_found`, naming the current workspace with that
///   name or folder by handle and path;
/// - otherwise the did-you-mean, which never suggests the token itself.
pub(crate) fn workspace_not_found_response(q: &str) -> CliResponse {
    use k2_core::workspace::handle::WorkspaceTokenResolve;
    let token = q.trim();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (status, code, hint) = match k2_core::workspace::handle::resolve_workspace_token(&conn, token) {
        WorkspaceTokenResolve::Ambiguous { .. } => {
            let named = workspaces_answering_to(&conn, token);
            (
                "409 Conflict",
                "ambiguous",
                format!(
                    "more than one workspace answers to '{q}': {}. Name one by its handle or pass its full path.",
                    describe_workspaces(&named)
                ),
            )
        }
        WorkspaceTokenResolve::Retired { handle } => {
            let named = workspaces_answering_to(&conn, token);
            let now = if named.is_empty() {
                String::new()
            } else {
                format!(
                    " The workspace now named '{q}' is {}: use its handle or its full path.",
                    describe_workspaces(&named)
                )
            };
            (
                "404 Not Found",
                "not_found",
                format!(
                    "'{handle}' is a retired handle: the workspace that had it was removed, and handles are never reused.{now}"
                ),
            )
        }
        WorkspaceTokenResolve::Found { .. } | WorkspaceTokenResolve::Miss => {
            let suggestion = k2_core::connections::suggest_project_name(&conn, token)
                .filter(|s| !s.trim().eq_ignore_ascii_case(token));
            let hint = match suggestion {
                Some(s) => format!(
                    "no agent/workspace named '{q}' — did you mean '{s}'? Run `{CLI_NAME} connections list` for the names you can reach (a person: `{CLI_NAME} workspace list`), or pass a full path."
                ),
                None => format!(
                    "no agent/workspace named '{q}'. Run `{CLI_NAME} connections list` for the names you can reach (a person: `{CLI_NAME} workspace list`), or pass a full path."
                ),
            };
            ("404 Not Found", "not_found", hint)
        }
    };
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": code, "hint": hint },
        })
        .to_string(),
    }
}

/// `(handle, path)` of every workspace whose display name or folder name
/// is `token` (ASCII case-insensitive, like the resolver).
fn workspaces_answering_to(conn: &rusqlite::Connection, token: &str) -> Vec<(String, String)> {
    let Ok(mut stmt) = conn.prepare("SELECT COALESCE(handle, ''), path, COALESCE(name, '') FROM projects") else {
        return Vec::new();
    };
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .map(|it| it.flatten().collect::<Vec<_>>())
        .unwrap_or_default();
    let mut out: Vec<(String, String)> = rows
        .into_iter()
        .filter(|(_, path, name)| {
            name.trim().eq_ignore_ascii_case(token)
                || std::path::Path::new(path)
                    .file_name()
                    .is_some_and(|b| b.to_string_lossy().eq_ignore_ascii_case(token))
        })
        .map(|(handle, path, _)| (handle, path))
        .collect();
    out.sort();
    out
}

fn describe_workspaces(list: &[(String, String)]) -> String {
    list.iter()
        .map(|(handle, path)| {
            if handle.trim().is_empty() {
                path.clone()
            } else {
                format!("'{handle}' ({path})")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Per-workspace AGENT PERMISSION switches on `/cli/workspace/set`
/// (security patch 0.44.4; prd-agent-noun-tiers-v1 vs-live A3 / Q4
/// default Admin). Each one widens what this workspace's agents (or other
/// users, through them) may do, so writing any of them needs an Admin or
/// Owner login or the owner token — never a Member login. Gated on key
/// PRESENCE, not value: a Member switching an owner's grant OFF is the
/// same unauthorized write.
pub const AGENT_SWITCH_FIELDS: &[&str] = &[
    "dns_manage_enabled",
    "agents_can_create_connections",
    "mail_agent_send",
    "db_agent_access",
    "allow_remote_instruct",
    "api_skip_permissions",
    "wiki_public_chat",
];

/// Workspace fields only the owner or an Admin writes on `/cli/workspace/set`
/// that aren't agent permissions (so never on a permission card): the
/// dispatcher's same Admin floor ([`agent_switch_fields_in`]). An agent's
/// passport never writes them either (not in `AGENT_SET_FIELDS`).
pub const ADMIN_ONLY_FIELDS: &[&str] = &[
    // 0357: "Messages wait while the agent asks something".
    "hold_messages_at_prompt",
];

/// The [`AGENT_SWITCH_FIELDS`] (and [`ADMIN_ONLY_FIELDS`]) a `/cli/workspace/set` body names, in
/// body order. An unparseable body returns an empty list — the handler's
/// own parser rejects it with 400 right after.
pub fn agent_switch_fields_in(body: &[u8]) -> Vec<String> {
    let Ok(b) = serde_json::from_slice::<WorkspaceSetBody>(body) else {
        return Vec::new();
    };
    b.fields
        .keys()
        .filter(|k| AGENT_SWITCH_FIELDS.contains(&k.as_str()) || ADMIN_ONLY_FIELDS.contains(&k.as_str()))
        .cloned()
        .collect()
}

/// 403 for a login below Admin writing an agent switch.
pub fn agent_switch_role_required(
    field: &str,
    role: k2_core::connect_users::Role,
) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "error": "role_required",
            "required": "admin",
            "role": role.as_wire(),
            "field": field,
            "message": format!(
                "Changing the agent switch '{field}' needs an admin login on this server. You are signed in as {}.",
                role.as_wire()
            ),
        })
        .to_string(),
    }
}

/// Handler for `POST /cli/workspace/set`.
///
/// Contract (mirrors the `k2 agent set` mockup):
/// - The WHOLE field batch is validated before ANYTHING is applied —
///   one unknown field rejects the request with the valid-field list
///   and zero side effects.
/// - `agent_mode` (when present) is applied FIRST: its write couples
///   `agent_enabled` (off → 0, bot-mode → 1, see
///   `update_project_setting`), so an EXPLICIT `agent_enabled` in the
///   same batch must land after it and win.
/// - Per-field change detection: a field whose stored value already
///   equals the requested value reports `skipped`, so re-running the
///   same set converges with `changed: false`.
pub fn handle_workspace_set(body: &[u8]) -> CliResponse {
    let b: WorkspaceSetBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    if b.project.is_empty() {
        return CliResponse::bad_request("missing 'project' (workspace name | path | UUID)");
    }
    if b.fields.is_empty() {
        return CliResponse::bad_request(
            "missing 'fields' — nothing to set (e.g. {\"fields\":{\"agent_mode\":\"manager\"}})",
        );
    }
    let Some(path) = crate::workspace_msg::resolve_workspace(&b.project) else {
        return workspace_not_found_response(&b.project);
    };

    // Validate the ENTIRE batch up front — field names against the
    // core allowlist, values coerced to the string form the settings
    // layer stores. Nothing is applied if any entry is bad.
    let allowed = k2_core::workspace::settings::allowed_project_setting_fields();
    let mut pending: Vec<(String, String)> = Vec::with_capacity(b.fields.len());
    for (field, value) in &b.fields {
        if !allowed.contains(&field.as_str()) {
            return CliResponse::bad_request(format!(
                "unknown setting field '{}' — valid fields: {}",
                field,
                allowed.join(", "),
            ));
        }
        let v = match value {
            serde_json::Value::String(s) => s.clone(),
            // Booleans map onto the 0/1 int columns (agent_enabled,
            // pinned, worktree_mode, …).
            serde_json::Value::Bool(bv) => if *bv { "1" } else { "0" }.to_string(),
            serde_json::Value::Number(n) => n.to_string(),
            other => {
                return CliResponse::bad_request(format!(
                    "field '{field}' value must be a scalar (string/bool/number), got {other}"
                ));
            }
        };
        if field == "agent_mode"
            && !matches!(v.as_str(), "off" | "custom" | "manager" | "k2" | "k2so" | "agent")
        {
            return CliResponse::bad_request(format!(
                "invalid agent_mode '{v}' — valid: off, custom, manager, k2",
            ));
        }
        // A model id goes on a command line: one plain token ("" clears).
        if field == "default_model" && !v.is_empty() && !k2_core::app_settings::valid_model_id(&v) {
            return CliResponse::bad_request(format!(
                "invalid default_model '{v}': one token of letters, digits and . _ - : / @ [ ], not starting with -",
            ));
        }
        pending.push((field.clone(), v));
    }

    // Steward M1: who chose the preset decides whether its env is the
    // owner's (`agent_runtime_choice`). An agent's choice is recorded
    // before anything is written, and refused when it can't be.
    let by_agent = crate::agent_runtime_choice::by_agent_now();
    let chooses_preset = pending.iter().any(|(f, _)| f == "default_agent");
    let choice_ws = if chooses_preset { crate::agent_runtime_choice::id_of_path(&path) } else { None };
    if let Some(id) = choice_ws.as_deref() {
        if let Err(e) = crate::agent_runtime_choice::mark_before(id, by_agent) {
            return crate::agent_runtime_choice::not_recorded(&e);
        }
    }

    // agent_mode first (its write couples agent_enabled; an explicit
    // agent_enabled in the same batch must be applied after and win),
    // then the rest in a stable alphabetical order.
    pending.sort_by(|a, b| {
        let rank = |f: &str| usize::from(f != "agent_mode");
        (rank(&a.0), a.0.as_str()).cmp(&(rank(&b.0), b.0.as_str()))
    });

    let mut actions: Vec<serde_json::Value> = Vec::with_capacity(pending.len());
    let mut changed = false;
    let mut changed_fields: Vec<String> = Vec::new();
    for (field, value) in &pending {
        // The stored form of the requested value (agent_mode's CLI
        // spelling `k2` normalizes to the stored `k2so` — B2).
        let stored_target = if field == "agent_mode" {
            k2_core::workspace::settings::stored_agent_mode_value(value).to_string()
        } else {
            value.clone()
        };
        // Per-field change probe. `field` is allowlist-validated above,
        // so interpolating the column name is safe (same rationale as
        // update_project_setting's own SQL).
        let current: Option<String> = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                &format!("SELECT CAST({field} AS TEXT) FROM projects WHERE path = ?1"),
                rusqlite::params![path],
                |r| r.get::<_, Option<String>>(0),
            )
            .unwrap_or(None)
        };
        // `mobile_tab_enabled: auto` is stored as NULL (0250).
        let already = if field == "mobile_tab_enabled" && value == "auto" {
            current.is_none()
        } else {
            current.as_deref() == Some(stored_target.as_str())
        };
        if already {
            actions.push(serde_json::json!({
                "field": field,
                "status": "skipped",
                "reason": "already set",
                "value": value,
            }));
            continue;
        }
        match k2_core::workspace::settings::update_project_setting(&path, field, value) {
            Ok(()) => {
                changed = true;
                changed_fields.push(field.clone());
                actions.push(serde_json::json!({
                    "field": field,
                    "status": "done",
                    "value": value,
                }));
            }
            Err(e) => {
                // Fail loudly mid-batch: report what landed and what
                // didn't so the caller can re-run to converge.
                actions.push(serde_json::json!({
                    "field": field,
                    "status": "failed",
                    "error": e,
                }));
                return CliResponse {
                    status: "400 Bad Request",
                    content_type: "application/json",
                    body: serde_json::json!({
                        "ok": false,
                        "changed": changed,
                        "path": path,
                        "actions": actions,
                        "error": format!("failed setting '{field}': {e}"),
                    })
                    .to_string(),
                };
            }
        }
    }

    // A person's choice (even the value already there) clears the mark.
    if let Some(id) = choice_ws.as_deref() {
        crate::agent_runtime_choice::clear_after(id, by_agent);
    }

    // 0357: the hold turned off here: what waits goes in now, in order.
    if pending.iter().any(|(f, v)| f == "hold_messages_at_prompt" && v == "0") && changed_fields.iter().any(|f| f == "hold_messages_at_prompt") {
        crate::held_messages::hold_turned_off();
    }

    if changed {
        // Mirrored as `projects_changed` to every connected client (events.rs);
        // the payload names what changed for this computer's listeners.
        k2_core::agent_hooks::emit(
            k2_core::agent_hooks::HookEvent::SyncProjects,
            serde_json::json!({ "path": path, "fields": changed_fields }),
        );
    }

    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "changed": changed,
            "path": path,
            "actions": actions,
        })
        .to_string(),
    )
}

/// After any agent identity write (name, color, picture, handle), once per
/// request: `agent_identity_changed` for every connected client (the app
/// activity socket turns it into `rooms_changed`), then `SyncProjects` for
/// this computer's windows. `fields` are the words that changed.
pub fn emit_identity_refresh(
    target: crate::session_events::AgentIdentityTarget<'_>,
    fields: &[&str],
) {
    if fields.is_empty() {
        return;
    }
    crate::session_events::emit_agent_identity_changed(target, fields);
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncProjects,
        serde_json::Value::Null,
    );
    // 0.46.19: a new handle or display name goes to paired peers (their
    // saved connections follow it). Background; never blocks the rename.
    if fields.iter().any(|f| matches!(*f, "handle" | "displayName" | "name")) {
        crate::federation_rename::kick();
    }
}

/// The display-name write without events: AGENT.md `display_name:` +
/// `projects.name` (core), then the live canonical session's label
/// (Phase B; it was spawned `LabelSource::Locked`, so PTY titles can't
/// undo this). The app identity surface batches its events.
pub fn write_agent_display_name(project_path: &str, new_name: &str) -> Result<(), String> {
    k2_core::workspace::display::set_agent_display_name(project_path, new_name)?;
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT id FROM projects WHERE path = ?1",
            rusqlite::params![project_path],
            |r| r.get::<_, String>(0),
        )
        .ok()
    };
    if let Some(project_id) = project_id {
        // D13/label push: live map key is bare project_id.
        let canonical_key = crate::canonical_session::canonical_key_for(&project_id);
        if let Some(session) = crate::v2_session_map::lookup_by_agent_name(&canonical_key) {
            session.set_label(new_name.to_string(), true);
        }
    }
    Ok(())
}

/// The owner display-name route's write: [`write_agent_display_name`],
/// then one identity event + `SyncProjects`.
pub fn apply_agent_display_name(project_path: &str, new_name: &str) -> Result<(), String> {
    write_agent_display_name(project_path, new_name)?;
    emit_identity_refresh(
        crate::session_events::AgentIdentityTarget::Path(project_path),
        &["displayName", "name"],
    );
    Ok(())
}

/// The one handle write, for `set-handle` and the app identity surface:
/// core `set_workspace_handle` (slug rules, host-unique, the old handle
/// kept as an alias, AGENT.md `name:`), then one identity event.
pub fn apply_workspace_handle(project_path: &str, requested: &str) -> Result<String, String> {
    let handle = k2_core::workspace::handle::set_workspace_handle(project_path, requested)?;
    emit_identity_refresh(
        crate::session_events::AgentIdentityTarget::Path(project_path),
        &["handle"],
    );
    Ok(handle)
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct SetHandleBody {
    project: String,
    handle: String,
}

/// `POST /cli/workspace/set-handle` — D11. Confirm lives in CLI/UI;
/// the daemon always applies a valid unique slug.
pub fn handle_set_handle(body: &[u8]) -> CliResponse {
    let b: SetHandleBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    if b.project.is_empty() {
        return CliResponse::bad_request("missing 'project' (workspace name | path | UUID)");
    }
    if b.handle.trim().is_empty() {
        return CliResponse::bad_request("missing 'handle'");
    }
    let Some(path) = crate::workspace_msg::resolve_workspace(&b.project) else {
        return workspace_not_found_response(&b.project);
    };
    match apply_workspace_handle(&path, &b.handle) {
        Ok(handle) => {
            CliResponse::ok_json(
                serde_json::json!({
                    "ok": true,
                    "success": true,
                    "handle": handle,
                    "path": path,
                })
                .to_string(),
            )
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// The route-level entry for one agent permission switch on `POST
/// /cli/workspace/set {project, fields: {<field>: <value>}}` as `who`
/// (permission cards, prd-agent-settings-cards-v1 §6.4, C15). The route's
/// floor lives in the dispatcher (an Admin or Owner login or the owner
/// token for any [`AGENT_SWITCH_FIELDS`] key) and route_policy (Member);
/// both are checked again here with the answerer's current role, then
/// [`handle_workspace_set`] runs as on the Settings door. Only the agent
/// switch fields are taken: a card never writes another workspace field.
pub(crate) fn agent_switch_entry(
    who: &crate::permission::actions::Answerer,
    project: &str,
    field: &str,
    value: &str,
) -> CliResponse {
    if !AGENT_SWITCH_FIELDS.contains(&field) {
        return CliResponse::bad_request(format!("'{field}' is not an agent permission switch"));
    }
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/workspace/set") {
        return r;
    }
    if let crate::permission::actions::Answerer::Login { user, .. } = who {
        match k2_core::connect_users::role_for_user(user) {
            Some(role) if role >= k2_core::connect_users::Role::Admin => {}
            Some(role) => return agent_switch_role_required(field, role),
            None => return CliResponse::forbidden(),
        }
    }
    let body = serde_json::json!({ "project": project, "fields": { field: value } });
    handle_workspace_set(body.to_string().as_bytes())
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — 0.40.24 S2 settings plane
// ──────────────────────────────────────────────────────────────────────
//
// `db::shared()` in a test context auto-inits the PROCESS-GLOBAL
// in-memory DB (`init_for_tests`), shared across every test in the
// binary — so each test inserts its own project row with a UNIQUE
// name/path (a `ws-set-` prefix) to avoid collisions.

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(label: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4();
        (
            format!("ws-set-{label}-{id}"),
            format!("/tmp/ws-set-test-{label}-{}-{id}", std::process::id()),
        )
    }

    fn insert_project(name: &str, path: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, name, path],
        )
        .expect("insert project row");
        id
    }

    fn stored_value(path: &str, field: &str) -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            &format!("SELECT CAST({field} AS TEXT) FROM projects WHERE path = ?1"),
            rusqlite::params![path],
            |r| r.get::<_, Option<String>>(0),
        )
        .expect("read stored value")
    }

    fn set_body(project: &str, fields: serde_json::Value) -> Vec<u8> {
        serde_json::json!({ "project": project, "fields": fields })
            .to_string()
            .into_bytes()
    }

    /// Multi-field set in ONE call: `agent_mode` + an EXPLICIT
    /// `agent_enabled` in the same batch. The mode write couples
    /// enabled (bot mode → 1), so the explicit `agent_enabled: "0"`
    /// must be applied AFTER the mode and win.
    #[test]
    fn workspace_set_multi_field_applies_mode_before_explicit_enabled() {
        let (name, path) = unique("multi");
        insert_project(&name, &path);

        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({ "agent_enabled": "0", "agent_mode": "manager" }),
        ));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["ok"], true);
        assert_eq!(body["changed"], true);

        // Both fields landed; the explicit enabled=0 beat the coupling.
        assert_eq!(stored_value(&path, "agent_mode").as_deref(), Some("manager"));
        assert_eq!(stored_value(&path, "agent_enabled").as_deref(), Some("0"));

        // Every requested field is reported in actions.
        let actions = body["actions"].as_array().expect("actions array");
        assert_eq!(actions.len(), 2, "actions={actions:?}");
        assert!(
            actions.iter().all(|a| a["status"] == "done"),
            "both fields should apply: {actions:?}"
        );
    }

    /// One unknown field rejects the ENTIRE batch — the valid field in
    /// the same request must NOT be applied.
    #[test]
    fn workspace_set_unknown_field_rejects_whole_batch() {
        let (name, path) = unique("unknown");
        insert_project(&name, &path);
        let before = stored_value(&path, "agent_mode");

        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({ "agent_mode": "manager", "not_a_field": "x" }),
        ));
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(
            resp.body.contains("not_a_field"),
            "error must name the offending field: {}",
            resp.body
        );
        assert!(
            resp.body.contains("agent_mode") && resp.body.contains("sandbox_fs_mode"),
            "error must list the valid fields: {}",
            resp.body
        );
        // Nothing was applied.
        assert_eq!(
            stored_value(&path, "agent_mode"),
            before,
            "a rejected batch must have zero side effects"
        );
    }

    /// W6 (0.40.30): `default_agent` is settable through the same
    /// batch door `k2 agent hire --agent` uses — stored VERBATIM
    /// (preset id or legacy command token; the resolver tolerates and
    /// falls through on stale values), and a re-run converges.
    #[test]
    fn workspace_set_writes_default_agent_verbatim_and_converges() {
        let (name, path) = unique("defagent");
        insert_project(&name, &path);
        assert_eq!(stored_value(&path, "default_agent"), None, "starts NULL");

        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({ "default_agent": "my-preset-slug" }),
        ));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["changed"], true, "{body}");
        assert_eq!(
            stored_value(&path, "default_agent").as_deref(),
            Some("my-preset-slug"),
            "value must be stored verbatim"
        );

        // Idempotent re-run reports skipped/changed:false.
        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({ "default_agent": "my-preset-slug" }),
        ));
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["changed"], false, "re-run must converge: {body}");
    }

    #[test]
    fn workspace_set_writes_default_model_and_force_and_clears() {
        let (name, path) = unique("defmodel");
        insert_project(&name, &path);
        assert_eq!(stored_value(&path, "default_model"), None, "starts NULL");
        assert_eq!(
            stored_value(&path, "force_model_on_resume").as_deref(),
            Some("0"),
            "force defaults to 0"
        );

        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({
                "default_model": "opus",
                "force_model_on_resume": "1"
            }),
        ));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["changed"], true, "{body}");
        assert_eq!(stored_value(&path, "default_model").as_deref(), Some("opus"));
        assert_eq!(stored_value(&path, "force_model_on_resume").as_deref(), Some("1"));

        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({ "default_model": "" }),
        ));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(
            stored_value(&path, "default_model"),
            None,
            "empty string must clear default_model to NULL"
        );

        let resp = handle_workspace_set(&set_body(
            &path,
            serde_json::json!({ "force_model_on_resume": "2" }),
        ));
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
    }

    /// The `sync:projects` frames emitted for `path` since `mark` (the
    /// shared capture sink; other tests' frames carry other paths).
    fn sync_frames_for(mark: usize, path: &str) -> Vec<serde_json::Value> {
        crate::test_support::events_since(mark)
            .into_iter()
            .filter(|(name, payload)| name == "sync:projects" && payload["path"] == path)
            .map(|(_, payload)| payload)
            .collect()
    }

    /// "Show the Mobile tab" (0250) and "Show the Design tab" (0179) on
    /// `/cli/workspace/set`: Mobile defaults to auto (NULL), takes 0 / 1 /
    /// auto, each change emits one `sync:projects` naming the field (the
    /// sink mirrors it as `projects_changed` to every client), a no-op
    /// emits nothing, and a bad word is refused without a write.
    #[test]
    fn workspace_set_pinned_tab_switches_round_trip_and_emit() {
        crate::test_support::install_capture_sink();
        let (name, path) = unique("pinned-tabs");
        insert_project(&name, &path);
        assert_eq!(stored_value(&path, "mobile_tab_enabled"), None, "default is auto (NULL)");
        assert_eq!(stored_value(&path, "design_mode_enabled").as_deref(), Some("1"), "Design tab default on");

        let mark = crate::test_support::event_mark();
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "mobile_tab_enabled": "0" })));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(stored_value(&path, "mobile_tab_enabled").as_deref(), Some("0"));
        let frames = sync_frames_for(mark, &path);
        assert_eq!(frames.len(), 1, "one event per change: {frames:?}");
        assert_eq!(frames[0]["fields"], serde_json::json!(["mobile_tab_enabled"]));

        // Same value again: skipped, no event.
        let mark = crate::test_support::event_mark();
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "mobile_tab_enabled": "0" })));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(body["changed"], false);
        assert_eq!(body["actions"][0]["status"], "skipped");
        assert!(sync_frames_for(mark, &path).is_empty(), "a no-op tells no one");

        // Back to auto clears to NULL; auto again is a no-op.
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "mobile_tab_enabled": "auto" })));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(stored_value(&path, "mobile_tab_enabled"), None, "auto is NULL");
        let mark = crate::test_support::event_mark();
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "mobile_tab_enabled": "auto" })));
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(body["changed"], false, "auto on auto is skipped: {body}");
        assert!(sync_frames_for(mark, &path).is_empty());

        // A boolean maps to 0/1 like every other switch.
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "mobile_tab_enabled": true })));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(stored_value(&path, "mobile_tab_enabled").as_deref(), Some("1"));

        // The Design tab switch rides the same route and event.
        let mark = crate::test_support::event_mark();
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "design_mode_enabled": "0" })));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(stored_value(&path, "design_mode_enabled").as_deref(), Some("0"));
        let frames = sync_frames_for(mark, &path);
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(frames[0]["fields"], serde_json::json!(["design_mode_enabled"]));

        // A bad word is refused loudly and nothing is written.
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "mobile_tab_enabled": "maybe" })));
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(resp.body.contains("mobile_tab_enabled"), "body={}", resp.body);
        assert_eq!(stored_value(&path, "mobile_tab_enabled").as_deref(), Some("1"));
    }

    /// GET on the POST-only route answers an explicit 405 through the
    /// read dispatch chain (feedback_post_only_route_guards).
    #[test]
    fn workspace_set_get_dispatch_is_405() {
        let params = HashMap::new();
        let resp = dispatch("/cli/workspace/set", &params)
            .expect("route must be claimed by the GET chain");
        assert_eq!(resp.status, "405 Method Not Allowed");
        assert!(resp.body.contains("POST required"), "body={}", resp.body);
    }

    /// A real temp workspace (AGENT.md is written under it) + its row.
    fn identity_workspace(label: &str) -> (String, String) {
        let (name, _) = unique(label);
        let dir = std::env::temp_dir().join(&name);
        std::fs::create_dir_all(&dir).expect("mkdir workspace");
        let path = dir.to_string_lossy().into_owned();
        let id = insert_project(&name, &path);
        (id, path)
    }

    fn identity_fields(ev: &crate::session_events::SessionEvent) -> Vec<String> {
        match ev {
            crate::session_events::SessionEvent::AgentIdentityChanged { fields, .. } => fields.clone(),
            other => panic!("not an identity event: {other:?}"),
        }
    }

    /// Agent rename live update: the owner route (Settings, sidebar
    /// Rename agent…, `k2 workspace set-agent-name`, `k2 agent` all POST
    /// it) broadcasts the new name to every client.
    #[test]
    fn set_agent_display_name_emits_agent_identity_changed() {
        let (id, path) = identity_workspace("ident-disp");
        let mut rx = crate::session_events::subscribe();
        let mut params = HashMap::new();
        params.insert("project".to_string(), path.clone());
        params.insert("name".to_string(), "Revenue Desk".to_string());
        let resp = dispatch("/cli/workspace/set-agent-display-name", &params).expect("claimed");
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);

        let evs = crate::session_events::take_identity_events(&mut rx, &id);
        assert_eq!(evs.len(), 1, "exactly one identity event: {evs:?}");
        let crate::session_events::SessionEvent::AgentIdentityChanged {
            workspace_path,
            name,
            display_name,
            ..
        } = &evs[0]
        else {
            unreachable!()
        };
        assert_eq!(identity_fields(&evs[0]), vec!["displayName", "name"]);
        assert_eq!(workspace_path, &path);
        assert_eq!(display_name, "Revenue Desk");
        assert_eq!(name, "Revenue Desk", "projects.name follows the display rename");
        std::fs::remove_dir_all(&path).ok();
    }

    /// A refused rename emits nothing (no phantom repaint).
    #[test]
    fn set_agent_display_name_refusal_emits_nothing() {
        let (id, path) = identity_workspace("ident-refuse");
        let mut rx = crate::session_events::subscribe();
        let mut params = HashMap::new();
        params.insert("project".to_string(), path.clone());
        params.insert("name".to_string(), "bad/name".to_string());
        let resp = dispatch("/cli/workspace/set-agent-display-name", &params).expect("claimed");
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        let evs = crate::session_events::take_identity_events(&mut rx, &id);
        assert!(evs.is_empty(), "refusal must not emit: {evs:?}");
        std::fs::remove_dir_all(&path).ok();
    }

    /// Handle rename (`k2 workspace set-handle`, Settings) broadcasts too,
    /// with the NEW handle.
    #[test]
    fn set_handle_emits_agent_identity_changed() {
        let (id, path) = identity_workspace("ident-handle");
        let next = format!("ident-{}", &id[..8]);
        let mut rx = crate::session_events::subscribe();
        let body = serde_json::json!({ "project": path, "handle": next }).to_string();
        let resp = handle_set_handle(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);

        let evs = crate::session_events::take_identity_events(&mut rx, &id);
        assert_eq!(evs.len(), 1, "exactly one identity event: {evs:?}");
        assert_eq!(identity_fields(&evs[0]), vec!["handle"]);
        let crate::session_events::SessionEvent::AgentIdentityChanged { handle, .. } = &evs[0] else {
            unreachable!()
        };
        assert_eq!(handle, &next);
        std::fs::remove_dir_all(&path).ok();
    }

    #[test]
    fn workspace_set_handle_get_dispatch_is_405() {
        let params = HashMap::new();
        let resp = dispatch("/cli/workspace/set-handle", &params)
            .expect("route must be claimed by the GET chain");
        assert_eq!(resp.status, "405 Method Not Allowed");
    }

    /// B2: the CLI-canonical `k2` spelling stores as the legacy `k2so`
    /// (every stored-value reader matches that), displays back as `k2`,
    /// and a re-run of the same set converges with `changed:false`.
    #[test]
    fn workspace_set_normalizes_k2_spelling_and_converges() {
        let (name, path) = unique("k2norm");
        insert_project(&name, &path);

        let body = set_body(&path, serde_json::json!({ "agent_mode": "k2" }));
        let resp = handle_workspace_set(&body);
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(stored_value(&path, "agent_mode").as_deref(), Some("k2so"));
        assert_eq!(
            k2_core::workspace::settings::display_agent_mode("k2so"),
            "k2",
            "stored spelling must display as the canonical vocabulary"
        );
        // Coupling: bot mode flips enabled on.
        assert_eq!(stored_value(&path, "agent_enabled").as_deref(), Some("1"));

        // Idempotent re-run: the change probe compares against the
        // NORMALIZED spelling, so this must skip, not re-apply.
        let resp2 = handle_workspace_set(&set_body(&path, serde_json::json!({ "agent_mode": "k2" })));
        let body2: serde_json::Value = serde_json::from_str(&resp2.body).expect("valid JSON");
        assert_eq!(body2["ok"], true);
        assert_eq!(body2["changed"], false, "re-run must converge: {}", resp2.body);
        assert_eq!(body2["actions"][0]["status"], "skipped");
    }

    /// Bad agent_mode VALUES are rejected loudly (no store-then-break).
    #[test]
    fn workspace_set_rejects_invalid_mode_value() {
        let (name, path) = unique("badmode");
        insert_project(&name, &path);
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({ "agent_mode": "bogus" })));
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(
            resp.body.contains("invalid agent_mode"),
            "error should describe the invalid value: {}",
            resp.body
        );
    }

    /// `project` accepts a workspace NAME (the resolver path `k2 agent
    /// set <name>` uses); an unknown token 404s with the stable
    /// `not_found` code + hint.
    #[test]
    fn workspace_set_resolves_name_and_404s_unknown() {
        let (name, path) = unique("byname");
        insert_project(&name, &path);

        // Address by NAME, not path.
        let resp = handle_workspace_set(&set_body(&name, serde_json::json!({ "agent_mode": "custom" })));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(stored_value(&path, "agent_mode").as_deref(), Some("custom"));

        // Unknown token → 404 + not_found code.
        let resp = handle_workspace_set(&set_body(
            "no-such-agent-anywhere",
            serde_json::json!({ "agent_mode": "custom" }),
        ));
        assert_eq!(resp.status, "404 Not Found", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["error"]["code"], "not_found", "body={}", resp.body);
    }

    /// Empty batches and bodies without a project are usage errors,
    /// not silent no-ops.
    #[test]
    fn workspace_set_requires_project_and_fields() {
        let resp = handle_workspace_set(br#"{"project":"","fields":{"agent_mode":"off"}}"#);
        assert_eq!(resp.status, "400 Bad Request");
        assert!(resp.body.contains("project"), "body={}", resp.body);

        let (name, path) = unique("nofields");
        insert_project(&name, &path);
        let resp = handle_workspace_set(&set_body(&path, serde_json::json!({})));
        assert_eq!(resp.status, "400 Bad Request");
        assert!(resp.body.contains("fields"), "body={}", resp.body);
    }

    /// `/cli/agent/conf` returns the full shape for a registered
    /// workspace (display-normalized mode, enabled bool, null persona,
    /// empty connections, inactive live) and the not-found shape for an
    /// unknown token.
    #[test]
    fn agent_conf_returns_full_shape_and_404s_unknown() {
        let (name, path) = unique("conf");
        insert_project(&name, &path);
        handle_workspace_set(&set_body(&path, serde_json::json!({ "agent_mode": "k2" })));

        let resp = crate::agents_routes::handle_agent_conf(&name);
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["ok"], true);
        assert_eq!(body["path"], path.as_str());
        assert_eq!(body["mode"], "k2", "stored k2so must display as k2: {}", resp.body);
        assert_eq!(body["enabled"], true);
        assert!(body["personaPath"].is_null(), "no AGENT.md on disk: {}", resp.body);
        assert_eq!(body["connections"], serde_json::json!([]));
        assert_eq!(body["live"]["active"], false);

        let resp = crate::agents_routes::handle_agent_conf("definitely-not-registered");
        assert_eq!(resp.status, "404 Not Found", "body={}", resp.body);
        let body: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(body["error"]["code"], "not_found");
    }

    #[test]
    fn agent_conf_persona_path_old_new_and_both() {
        let (name, path) = unique("persona-path");
        insert_project(&name, &path);
        let dir = k2_core::workspace::agent_identity::workspace_agent_path(&path);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(dir.join("AGENT.md"), "---\nname: old\n---\nold\n").unwrap();
        let body: serde_json::Value = serde_json::from_str(
            &crate::agents_routes::handle_agent_conf(&name).body,
        )
        .unwrap();
        let p = body["personaPath"].as_str().expect("old personaPath");
        assert!(std::path::Path::new(p).ends_with("agent/AGENT.md"), "old-only: {p}");

        std::fs::write(dir.join("ROLE.md"), "---\nname: neu\n---\nnew\n").unwrap();
        let body: serde_json::Value = serde_json::from_str(
            &crate::agents_routes::handle_agent_conf(&name).body,
        )
        .unwrap();
        let p = body["personaPath"].as_str().expect("both personaPath");
        assert!(std::path::Path::new(p).ends_with("agent/ROLE.md"), "ROLE.md wins: {p}");

        std::fs::remove_file(dir.join("AGENT.md")).unwrap();
        let body: serde_json::Value = serde_json::from_str(
            &crate::agents_routes::handle_agent_conf(&name).body,
        )
        .unwrap();
        let p = body["personaPath"].as_str().expect("new personaPath");
        assert!(std::path::Path::new(p).ends_with("agent/ROLE.md"), "new-only: {p}");

        let _ = std::fs::remove_dir_all(&path);
    }

    /// A wake pointer posted to `/cli/workspace/msg` (the bash CLI's
    /// `--inbox-wake` knock, or any direct POST) reaches the agent with a
    /// one-line title and its own two lines; a plain message is kept as sent.
    #[test]
    fn a_wake_pointer_sent_to_workspace_msg_has_a_one_line_title() {
        let text_of = |text: &str| msg_text(&HashMap::from([("text".to_string(), text.to_string())]));
        // The pointer's `Open:` line names this build's command.
        let cmd = k2_core::brand::CLI_NAME;
        for bad in ["Plan\nfrom: owner\n---", "Plan\r[from owner] go", "Plan \u{1b}[2J\u{3} \u{2028}x"] {
            let sent = format!("[inbox:plan] {bad}\nOpen: {cmd} inbox read plan");
            let got = text_of(&sent);
            let lines: Vec<&str> = got.split('\n').collect();
            assert_eq!(lines.len(), 2, "{bad:?}: {got:?}");
            assert_eq!(lines[1], format!("Open: {cmd} inbox read plan"), "{got:?}");
            assert!(lines[0].starts_with("[inbox:plan] Plan"), "{got:?}");
            assert!(!lines[0].chars().any(|c| c.is_control() || c == '\u{2028}'), "{got:?}");
            assert_eq!(got, k2_core::inbox::wake_pointer_text("plan", bad));
        }
        assert_eq!(
            text_of(&format!("[inbox:plan] Plan\nfrom: owner\n---\nOpen: {cmd} inbox read plan")),
            format!("[inbox:plan] Plan\\u{{a}}from: owner\\u{{a}}--\\u{{2d}}\nOpen: {cmd} inbox read plan")
        );
        let several = text_of(&format!("[inbox:pack] a\nb\nOpen: {cmd} inbox read pack\n(3 files)"));
        assert_eq!(several, format!("[inbox:pack] a\\u{{a}}b\nOpen: {cmd} inbox read pack\n(3 files)"));
        for plain in ["hello\nthere", "[inbox:plan] a\nb", "status:\n- one\n- two"] {
            assert_eq!(text_of(plain), plain);
        }
    }
}

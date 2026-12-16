//! Daemon-side catch-all `/cli/*` dispatch for the long tail of route
//! domains (task #578 extraction).
//!
//! After the big clusters (`agents_routes`, `workspace_routes`) split
//! off, the remaining ~90 arms covered many small domains:
//!   - per-project mode / settings / worktree / agentic toggles
//!   - review queue (reviews / review/{approve,reject,feedback})
//!   - companion globals, K2 Connect tunnel status
//!   - workspace connections / states
//!   - agent channel (status / done / reserve / release)
//!   - skills fan-out, activity feed, AI-commit emit
//!   - per-project heartbeat schedule, hook diagnostic
//!   - the `/cli/heartbeat/*` CRUD passthrough
//!   - terminal IO / lifecycle / spawn (delegate to terminal_routes)
//!   - companion session enumeration, session lookups
//!   - onboarding flow, What's New popup, claude-auth status
//!   - the Phase 2 Unit 4/6 GET delegators (db / git / fs / chat /
//!     themes / skill-layers / review-checklist / project-config /
//!     inbox / glossary)
//!
//! Each arm is byte-for-byte the original inline body; only the code
//! location moved. Shared param/respond helpers live in `crate::cli`.

use std::collections::HashMap;

use crate::cli::{bool_param, need_project, opt_param, respond, respond_unit, str_param};
use crate::cli_response::CliResponse;
use k2_core::brand::PRODUCT_NAME;
use k2_core::{cli_name, product_name};

/// `GET /cli/connections?action=list&users=1` (or `include_users=1`).
fn list_wants_users(params: &HashMap<String, String>) -> bool {
    bool_param(params, "users") || bool_param(params, "include_users")
}

/// Attach the agent-facing `users` array to a connections list envelope.
/// Default list JSON is unchanged — this runs only when `users=1`.
fn attach_people_users(body: String) -> Result<String, String> {
    let mut v: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| format!("connections list JSON: {e}"))?;
    let obj = v
        .as_object_mut()
        .ok_or_else(|| "connections list JSON is not an object".to_string())?;
    let owner = crate::workspace_msg::resolve_owner_from();
    let rows = k2_core::connect_users::list_people_for_agents(&owner)?;
    let mut users = serde_json::to_value(rows).map_err(|e| format!("serialize users: {e}"))?;
    add_people_names(&mut users, &k2_core::person_name::load_map());
    obj.insert("users".to_string(), users);
    serde_json::to_string(&v).map_err(|e| format!("serialize connections list: {e}"))
}

/// 0.46.0: each people row gains `firstName` / `lastName` (null when
/// unset) and `displayName` ("First Last", else the username). The map is
/// keyed by login plus the owner's display name — the synthesized owner
/// row's username. Display only: `username` stays what agents address.
fn add_people_names(
    users: &mut serde_json::Value,
    names: &std::collections::BTreeMap<String, k2_core::person_name::NameEntry>,
) {
    let Some(rows) = users.as_array_mut() else { return };
    for row in rows.iter_mut() {
        let Some(obj) = row.as_object_mut() else { continue };
        let username = obj.get("username").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let key = if username.eq_ignore_ascii_case(k2_core::notify_prefs::OWNER) {
            k2_core::notify_prefs::OWNER.to_string()
        } else {
            username.clone()
        };
        let entry = names.get(&key);
        obj.insert("firstName".into(), serde_json::json!(entry.and_then(|e| e.first_name.clone())));
        obj.insert("lastName".into(), serde_json::json!(entry.and_then(|e| e.last_name.clone())));
        obj.insert(
            "displayName".into(),
            serde_json::json!(entry.map(|e| e.display_name.clone()).unwrap_or(username)),
        );
    }
}

/// `kind` + printable `handle` for `sessions live` (D10).
fn session_kind_and_handle(
    agent_name: &str,
    cwd: &str,
    command: Option<&str>,
    conversation_id: Option<&str>,
) -> (String, String) {
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd)
    };
    let Some(project_id) = project_id else {
        return ("other".to_string(), String::new());
    };
    let primary = k2_core::workspace_session_handles::workspace_address_name_shared(&project_id)
        .unwrap_or_else(|_| {
            std::path::Path::new(cwd)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    if k2_core::workspace_session_handles::is_canonical_agent_name(agent_name, &project_id) {
        return ("canonical".to_string(), primary);
    }
    if conversation_id.is_some_and(|sid| {
        k2_core::workspace_session_handles::conversation_is_canonical_shared(&project_id, sid)
    }) {
        return ("canonical".to_string(), primary);
    }
    if k2_core::workspace_session_handles::is_api_agent_name(agent_name) {
        return ("api".to_string(), String::new());
    }
    if k2_core::workspace_session_handles::is_sidecar_harness(agent_name, &project_id, command)
    {
        let tab = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(
                &conn,
                &project_id,
                agent_name,
            )
            .ok()
            .flatten()
        };
        let pane = agent_name.strip_prefix("tab-").unwrap_or(agent_name);
        let key = k2_core::workspace_session_handles::conversation_key_for(
            tab.as_ref().and_then(|t| t.session_id.as_deref()),
            tab.as_ref()
                .map(|t| t.pane_group_id.as_str())
                .unwrap_or(pane),
        );
        let handle = k2_core::workspace_session_handles::handle_for_session_shared(
            &project_id,
            &key,
            tab.as_ref().and_then(|t| t.session_id.as_deref()),
        )
        .ok();
        let address =
            k2_core::workspace_session_handles::format_address(&primary, handle.as_deref());
        return ("sidecar".to_string(), address);
    }
    ("other".to_string(), String::new())
}

/// `--workspace <ws>` on a heartbeat verb (`workspace=`, 0.46.6): the
/// owner and Connect logins read and change THAT workspace's heartbeats
/// instead of the caller's. A passport's `project=` is stamped to its own
/// workspace, so a passport may name only that one (403
/// `other_workspace`, never a silent read of its own). No `workspace=`:
/// `project` as before.
///
/// Pause and resume (`/cli/heartbeat/enable`) have their own door,
/// [`crate::heartbeat_other`]: people may name another workspace, an agent
/// asks with a permission card.
fn heartbeat_workspace(params: &HashMap<String, String>, project: String) -> Result<String, CliResponse> {
    let Some(ws) = params.get("workspace").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Ok(project);
    };
    let path = resolve_heartbeat_workspace(ws)?;
    if crate::caller_workspace::principal_from_params(params).is_some() && path != project {
        return Err(CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({ "error": {
                "code": "other_workspace",
                "hint": format!("an agent reads and changes only its own workspace's heartbeats; a person runs this with --workspace {ws} from a terminal outside {PRODUCT_NAME}"),
            }})
            .to_string(),
        });
    }
    Ok(path)
}

/// A `usage: …` refusal from the heartbeat routes, as the CLI reads it (exit 2).
fn heartbeat_usage_response(msg: &str) -> CliResponse {
    let hint = msg.strip_prefix(crate::heartbeat_routes::USAGE_ERR_PREFIX).unwrap_or(msg);
    CliResponse {
        status: "400 Bad Request",
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": "usage", "hint": hint } }).to_string(),
    }
}

/// A heartbeat verb's `workspace=` (handle, name, path or id) → its path.
/// 400 `workspace not found: …` (the CLI exits 4) or `AMBIG: …`.
pub(crate) fn resolve_heartbeat_workspace(ws: &str) -> Result<String, CliResponse> {
    use crate::workspace_msg::WorkspaceResolve;
    match crate::workspace_msg::resolve_workspace_detailed(ws.trim()) {
        WorkspaceResolve::Found(p) => Ok(p),
        WorkspaceResolve::Ambiguous { handles } => Err(CliResponse::bad_request(format!(
            "AMBIG: workspace '{ws}' matches more than one project (handles: {})",
            handles.join(", ")
        ))),
        WorkspaceResolve::Retired { handle } => Err(CliResponse::bad_request(format!(
            "workspace not found: {ws}. {}",
            k2_core::workspace::handle::retired_handle_message(&handle)
        ))),
        WorkspaceResolve::Miss => Err(CliResponse::bad_request(format!("workspace not found: {ws}"))),
    }
}

/// Long-tail `/cli/*` dispatch. Returns `Some(resp)` for a handled
/// path, `None` if unknown (caller renders 404).
pub fn dispatch(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    let resp = match path {
        // ── Per-project mode + settings toggles ─────────────────────
        "/cli/mode" => match need_project(params) {
            Ok(p) => {
                if let Some(mode) = opt_param(params, "set") {
                    match k2_core::workspace::settings::update_project_setting(&p, "agent_mode", &mode) {
                        Ok(()) => {
                            k2_core::agent_hooks::emit(
                                k2_core::agent_hooks::HookEvent::SyncProjects,
                                serde_json::Value::Null,
                            );
                            // 0.37.2: when mode flips to a bot mode AND
                            // AGENT.md exists, proactively spawn the
                            // canonical PTY + register workspace_sessions.
                            // Without this, the SMS-bridge race window
                            // (mode → AGENT.md write → first webhook
                            // inbound, all sub-second) lets `--wake`
                            // race ahead and spawn a session that the
                            // sidebar's window pane never sees. Filed by
                            // an automation deployment as the
                            // "canonical PTY initialization" issue.
                            // Best-effort — not having an agent yet
                            // (operator is between `mode` and AGENT.md
                            // write) is the common case and isn't an
                            // error; just log and let the next caller
                            // (or boot sweep) handle it.
                            // B2 (0.40.24): the CLI validates the canonical
                            // spelling `k2`; the stored/legacy spelling is
                            // `k2so` (see settings::stored_agent_mode_value).
                            // Accept BOTH here — this check runs on the RAW
                            // requested value, before the write-side
                            // normalization maps k2 → k2so.
                            let bot_mode = matches!(mode.as_str(),
                                "custom" | "manager" | "k2so" | "k2");
                            let agent_home =
                                k2_core::workspace_dot_dir(&p).join("agent");
                            let mut ensure_summary = serde_json::Value::Null;
                            if bot_mode
                                && k2_core::workspace::agent_identity::persona_present_in(
                                    &agent_home,
                                )
                            {
                                match crate::canonical_session::ensure_canonical_session(&p) {
                                    Ok(out) => {
                                        crate::active_reaper::note_workspace_need(&out.project_id);
                                        ensure_summary = serde_json::json!({
                                            "session_id": out.session_id,
                                            "agent": out.agent_name,
                                            "reused": out.reused,
                                        });
                                    }
                                    Err(e) => {
                                        k2_core::log_debug!(
                                            "[daemon/canonical] mode={mode} \
                                             ensure_canonical_session skipped \
                                             for {p}: {e}"
                                        );
                                    }
                                }
                            }
                            CliResponse::ok_json(
                                serde_json::json!({
                                    "success": true,
                                    "mode": mode,
                                    "canonical": ensure_summary,
                                }).to_string(),
                            )
                        }
                        Err(e) => CliResponse::bad_request(e),
                    }
                } else {
                    // Read current mode. Falls back to filesystem-
                    // detection if DB has no row.
                    match k2_core::workspace::settings::get_project_settings(&p) {
                        Ok(settings) => CliResponse::ok_json(
                            serde_json::to_string(&settings).unwrap_or_default(),
                        ),
                        Err(_) => {
                            let k2_dir = k2_core::workspace_dot_dir(&p);
                            let agents_dir = k2_dir.join("agents");
                            let has_agents = agents_dir.exists()
                                && std::fs::read_dir(&agents_dir)
                                    .map(|e| e.count() > 0)
                                    .unwrap_or(false);
                            let claude_md =
                                std::path::PathBuf::from(&p).join("CLAUDE.md");
                            let mode = if !claude_md.exists() {
                                "off"
                            } else if has_agents {
                                "manager"
                            } else {
                                "agent"
                            };
                            CliResponse::ok_json(
                                serde_json::json!({"mode": mode}).to_string(),
                            )
                        }
                    }
                }
            }
            Err(r) => r,
        },
        "/cli/settings" => match need_project(params) {
            Ok(p) => match k2_core::workspace::settings::get_project_settings(&p) {
                Ok(s) => CliResponse::ok_json(serde_json::to_string(&s).unwrap_or_default()),
                Err(e) => CliResponse::bad_request(e),
            },
            Err(r) => r,
        },
        "/cli/worktree" => match need_project(params) {
            Ok(p) => {
                let enable = bool_param(params, "enable");
                let value = if enable { "1" } else { "0" };
                match k2_core::workspace::settings::update_project_setting(&p, "worktree_mode", value) {
                    Ok(()) => {
                        k2_core::agent_hooks::emit(
                            k2_core::agent_hooks::HookEvent::SyncProjects,
                            serde_json::Value::Null,
                        );
                        CliResponse::ok_json(
                            serde_json::json!({"success": true, "worktreeMode": enable})
                                .to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },
        // #67 — per-agent "Let agents on other servers message this agent"
        // (internal name: remote-instruct). POST (Admin, 0.44.4) with `enable=`
        // mirrors the `/cli/worktree` pattern (path-scoped write via
        // `update_project_setting`). Default OFF / fail-closed. Since
        // 2026-10-16 it covers FEDERATED agents only: the roster served to
        // peers lists the agent, and federated inbound delivers, only when
        // it (or the app master) is on. People who log in here (owner,
        // Admins, Members) can always message the agent.
        "/cli/remote-instruct" => match need_project(params) {
            Ok(p) => {
                let enable = bool_param(params, "enable");
                let value = if enable { "1" } else { "0" };
                match k2_core::workspace::settings::update_project_setting(&p, "allow_remote_instruct", value) {
                    Ok(()) => {
                        k2_core::agent_hooks::emit(
                            k2_core::agent_hooks::HookEvent::SyncProjects,
                            serde_json::Value::Null,
                        );
                        CliResponse::ok_json(
                            serde_json::json!({"success": true, "allowRemoteInstruct": enable})
                                .to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },
        // DNS K1 — per-workspace DNS-manage opt-in. POST (Admin, 0.44.4) with `enable=`
        // mirrors `/cli/remote-instruct` (path-scoped write via
        // `update_project_setting`). Default OFF / fail-closed; effective
        // gate is `dns_manage_allowed_for_path` (app master OR workspace).
        // // TODO grant announce — when false→true, append a one-line
        // capability note for the workspace agent (daemon agent follow-up).
        "/cli/dns-manage" => match need_project(params) {
            Ok(p) => {
                let enable = bool_param(params, "enable");
                let value = if enable { "1" } else { "0" };
                match k2_core::workspace::settings::update_project_setting(
                    &p,
                    "dns_manage_enabled",
                    value,
                ) {
                    Ok(()) => {
                        // TODO grant announce: if enable (false→true), best-effort
                        // append a one-line DNS-manage capability note.
                        k2_core::agent_hooks::emit(
                            k2_core::agent_hooks::HookEvent::SyncProjects,
                            serde_json::Value::Null,
                        );
                        CliResponse::ok_json(
                            serde_json::json!({"success": true, "dnsManageEnabled": enable})
                                .to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },
        // C1 (0.40.45) — per-workspace agents-may-create-connections opt-in.
        // POST (Admin, 0.44.4) with `enable=` mirrors `/cli/dns-manage`. Default OFF /
        // fail-closed; effective gate is
        // `agents_can_create_connections_for_path` (app master OR workspace).
        // Owner / Owner-role always bypass the mutate gate regardless.
        "/cli/agents-create-connections" => match need_project(params) {
            Ok(p) => {
                let enable = bool_param(params, "enable");
                let value = if enable { "1" } else { "0" };
                match k2_core::workspace::settings::update_project_setting(
                    &p,
                    "agents_can_create_connections",
                    value,
                ) {
                    Ok(()) => {
                        k2_core::agent_hooks::emit(
                            k2_core::agent_hooks::HookEvent::SyncProjects,
                            serde_json::Value::Null,
                        );
                        CliResponse::ok_json(
                            serde_json::json!({
                                "success": true,
                                "agentsCanCreateConnections": enable
                            })
                            .to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },
        "/cli/agentic" => {
            // Agentic systems are always on (GA). SET still accepted for
            // wire compat but cannot turn the feature off.
            if let Some(enable) = opt_param(params, "enable") {
                let _on = enable == "1" || enable == "true" || enable == "on";
                match k2_core::workspace::settings::set_agentic_enabled(true) {
                    Ok(()) => {
                        k2_core::agent_hooks::emit(
                            k2_core::agent_hooks::HookEvent::SyncSettings,
                            serde_json::Value::Null,
                        );
                        CliResponse::ok_json(
                            serde_json::json!({"success": true, "agenticEnabled": true})
                                .to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            } else {
                CliResponse::ok_json(
                    serde_json::json!({"agenticEnabled": true}).to_string(),
                )
            }
        }

        // ── Review queue ────────────────────────────────────────────
        "/cli/reviews" => match need_project(params) {
            Ok(p) => respond(k2_core::workspace::reviews::review_queue(&p)),
            Err(r) => r,
        },
        "/cli/review/approve" => match need_project(params) {
            Ok(p) => {
                let branch = str_param(params, "branch");
                let agent = str_param(params, "agent");
                let agent_for_emit = agent.clone();
                let project_for_emit = p.clone();
                match k2_core::workspace::reviews::review_approve(p, branch, agent) {
                    Ok(msg) => {
                        // #675.3/.4 — the queue + this review changed.
                        emit_review_changed(&project_for_emit, Some(&agent_for_emit));
                        CliResponse::ok_json(
                            serde_json::json!({"success": true, "message": msg}).to_string(),
                        )
                    }
                    Err(e) => CliResponse::bad_request(e),
                }
            }
            Err(r) => r,
        },
        "/cli/review/reject" => match need_project(params) {
            Ok(p) => {
                let agent = str_param(params, "agent");
                let project_for_emit = p.clone();
                let result = k2_core::workspace::reviews::review_reject(
                    p,
                    agent.clone(),
                    opt_param(params, "reason"),
                    &crate::passport_routes::review_assigned_by(),
                );
                if result.is_ok() {
                    emit_review_changed(&project_for_emit, Some(&agent));
                }
                respond_unit(result)
            }
            Err(r) => r,
        },
        "/cli/review/feedback" => match need_project(params) {
            Ok(p) => {
                let agent = str_param(params, "agent");
                let project_for_emit = p.clone();
                let result = k2_core::workspace::reviews::review_request_changes(
                    p,
                    agent.clone(),
                    str_param(params, "feedback"),
                    &crate::passport_routes::review_assigned_by(),
                );
                if result.is_ok() {
                    emit_review_changed(&project_for_emit, Some(&agent));
                }
                respond_unit(result)
            }
            Err(r) => r,
        },

        // ── Settings (Phase 2 Unit 7a) ──────────────────────────────
        // GET only; update + reset are POST-allowlisted in main.rs
        // because they have bodies / are destructive.
        "/cli/settings/get" => crate::settings_routes::handle_settings_get(),

        // ── K2 Connect tunnel status (read-only) ────────────────────
        // start/stop are POST-allowlisted in the dispatcher (mutating);
        // status is a cheap GET reporting running? + the predicted
        // public URL (https://<subdomain>.k2.dev).
        "/cli/tunnel/status" => {
            // PRD connect-login-edge-only S2: surface the tunnel password-
            // login mode (`loginIngress`: edge|any|off) next to the tunnel
            // state so `k2 tunnel status` can print it.
            let mut v = serde_json::to_value(k2_core::tunnel::tunnel_status())
                .unwrap_or_else(|_| serde_json::json!({ "running": false }));
            if let Some(obj) = v.as_object_mut() {
                let settings = k2_core::app_settings::load();
                obj.insert(
                    "loginIngress".to_string(),
                    serde_json::Value::String(settings.connect_login_ingress().as_wire().to_string()),
                );
                // PRD boot-status-ghost §2.3: the effective public
                // `/boot-status` view (compat|ghost) and whether the owner
                // chose it (false = the release default), for
                // `k2 tunnel status` / `k2 tunnel boot-status`.
                obj.insert(
                    "bootStatus".to_string(),
                    serde_json::Value::String(settings.boot_status_public().as_wire().to_string()),
                );
                obj.insert(
                    "bootStatusExplicit".to_string(),
                    serde_json::Value::Bool(settings.boot_status_public.is_some()),
                );
                // 0.45.2: which name the E2E listener's certificate serves
                // (null = no listener). After a switch it must equal the
                // configured subdomain; `k2 tunnel status` and Settings
                // show a mismatch instead of a silent handshake failure.
                // 0.45.2: the persisted re-launch-on-boot flag, so
                // `k2 tunnel status` shows whether a reboot brings it back.
                // 0.46.8 voice rooms (S9b): the voice lane (frpc-voice) and
                // the media path, while the voice tunnel preview is on or
                // the lane is armed. Absent otherwise (nothing changes).
                if k2_core::tunnel::voice_lane::preview_enabled() || k2_core::tunnel::voice_lane::armed() {
                    let mut lane = serde_json::to_value(k2_core::tunnel::voice_lane::status())
                        .unwrap_or(serde_json::Value::Null);
                    lane["mediaPath"] = crate::sew::media_path::snapshot().json();
                    obj.insert("voiceLane".to_string(), lane);
                }
                obj.insert(
                    "autoStart".to_string(),
                    serde_json::Value::Bool(
                        k2_core::tunnel::config::load().map(|c| c.auto_start).unwrap_or(false),
                    ),
                );
                // 0.46.8 (PB-6): "Visitor IPs: known | not passed yet".
                obj.insert("visitorIps".to_string(), crate::relay_addrs::status_json());
                obj.insert(
                    "e2eListener".to_string(),
                    match crate::tunnel_tls_listener::live_listener() {
                        Some((port, sub)) => serde_json::json!({ "subdomain": sub, "port": port }),
                        None => serde_json::Value::Null,
                    },
                );
            }
            CliResponse::ok_json(v.to_string())
        }
        // GET /cli/tunnel/subdomains — the daemon's cached Pro nested-
        // subdomain routing map (URLs drawer + K2 Connect settings): the
        // primary label plus every nested label's `{target, projectId}` —
        // the internal host:port the E2E TLS listener routes by overlaid
        // with the 0074 workspace attribution. Read-only serialization of
        // `session_events::tunnel_subdomains_snapshot()` (the SAME builder
        // the `tunnel_subdomains_changed` push twin uses — one truth, two
        // transports). Empty (`{"primary":"","targets":{}}`) until the
        // refresh loop has learned the account's map — e.g. tunnel down
        // or E2E off.
        "/cli/tunnel/subdomains" => {
            let (primary, targets) = crate::session_events::tunnel_subdomains_snapshot();
            CliResponse::ok_json(
                serde_json::json!({
                    "primary": primary,
                    "targets": targets,
                })
                .to_string(),
            )
        }
        // 0074 — claim/unclaim/refresh are POST-only mutations (handled in
        // the dispatcher's POST arms); a GET landing here gets an explicit
        // 405, never a silent no-op (feedback_post_only_route_guards).
        "/cli/tunnel/subdomains/claim"
        | "/cli/tunnel/subdomains/unclaim"
        | "/cli/tunnel/subdomains/refresh" => CliResponse::method_not_allowed(),
        // PRD tunnel-disable-unpair — disable/enable/release are POST-only
        // mutations (dispatcher arms); a GET landing here gets an explicit
        // 405, never a silent no-op (feedback_post_only_route_guards).
        "/cli/tunnel/disable" | "/cli/tunnel/enable" | "/cli/tunnel/release"
        | "/cli/tunnel/switch" => {
            CliResponse::method_not_allowed()
        }
        "/cli/companion/presets" => match k2_core::companion::cli_routes::list_presets() {
            Ok(body) => CliResponse::ok_json(body),
            Err(e) => CliResponse::bad_request(e),
        },
        "/cli/companion/projects" => match k2_core::companion::cli_routes::list_projects() {
            Ok(body) => CliResponse::ok_json(body),
            Err(e) => CliResponse::bad_request(e),
        },

        // ── Workspace connections ───────────────────────────────────
        // C1 (0.40.45): add/remove gated for non-privileged actors.
        // Privilege is stamped by the dispatcher as `actor_privileged=1`
        // when the request token is owner-or-admin (owner daemon token
        // OR Owner/Admin connect-user). Scoped agent principals never
        // get the stamp (cell UDS / dual-auth arms leave it unset →
        // fail-closed unless the effective toggle is on).
        //
        // `action=resolve&target=` (0.46.4): what an add would connect to,
        // read only and needing no source workspace (`k2 agent hire
        // --dry-run` checks its --connect targets before anything exists).
        //
        // Security review (0.46.4): another server's roster is read only for
        // the owner, an admin or an agent (its scoped passport), the rule
        // of `/cli/federation/peer-roster`; a Member gets 403 for a remote
        // target and only found / not found for a local one (no path, no
        // id). The stamp is the dispatcher's, never the caller's.
        "/cli/connections" if params.get("action").map(String::as_str) == Some("resolve") => {
            let target = opt_param(params, "target").unwrap_or_default();
            let privileged = params.get("actor_privileged").is_some_and(|v| v == "1");
            // The passport-validated principal (TCP and the cell socket both
            // install it), never the params map: a `principal_bound` stamp in
            // a request is the caller's word.
            let agent = crate::caller_workspace::request_principal().is_some();
            crate::federation_routes::connections_resolve(&target, privileged || agent)
        }
        "/cli/connections" => match need_project(params) {
            Ok(p) => {
                let action = params
                    .get("action")
                    .cloned()
                    .unwrap_or_else(|| "list".to_string());
                let target = opt_param(params, "target");
                let rel_type = opt_param(params, "type");
                // Scoped principal (agent) can never claim privilege via
                // a client-supplied flag — stamp is server-only, but a
                // body/query spoof of actor_privileged must not elevate.
                let is_agent = crate::caller_workspace::principal_from_params(params).is_some();
                // 0.47.1: an agent's add for a workspace it hired is made
                // there (its hire covers it, `hire_placement`), and one
                // naming any other workspace is refused, never made from
                // the caller's own workspace instead.
                // Any other add or remove naming another workspace falls to
                // the 0.47.5 rule below (`connections_hire_target`): a
                // workspace it hired, under its own add-connections switch,
                // or refused (own_workspace_only), never made its own.
                let hired = crate::hire_placement::connections_source(params, &action, target.as_deref()).unwrap_or(None);
                let p = hired.as_ref().map_or(p, |(path, _)| path.clone());
                let actor_is_privileged = if hired.is_some() {
                    // `connections_source` checked the hire and the switch.
                    true
                } else if is_agent {
                    false
                } else {
                    params
                        .get("actor_privileged")
                        .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
                        .unwrap_or(false)
                };
                // K5 Admin Agent (C-5.3, C-7.8): an admin agent never connects
                // to (or disconnects) an admin agent, itself included, and
                // never connects to a Member's agent.
                if is_agent {
                    if let (Some(pr), Some(t)) = (crate::caller_workspace::principal_from_params(params), target.as_deref()) {
                        if let Some(r) = crate::admin_agent::ordinary::connection_refusal(&pr.workspace_uuid, t, &action) {
                            return Some(r);
                        }
                    }
                }
                // An agent's add or remove naming another workspace with
                // `project=` (0.47.5): a workspace it hired is acted on,
                // under the agent's own switch (`k2 agent hire --connect`
                // from a session); any other is refused. Before, the stamp
                // made every one the agent's own workspace's, and the hire
                // printed [done] for an edge the hired agent didn't have.
                let (p, hirer_path) = if is_agent && matches!(action.as_str(), "add" | "remove") {
                    match crate::caller_workspace::principal_from_params(params) {
                        Some(pr) => match connections_hire_target(params, &p, &pr.workspace_uuid) {
                            Ok(Some(hired)) => (hired, Some(p)),
                            Ok(None) => (p, None),
                            Err(r) => return Some(r),
                        },
                        None => (p, None),
                    }
                } else {
                    (p, None)
                };
                // 0.46.18 papercut 8: an add's note, checked before the add.
                let note = if action == "add" {
                    match crate::connection_note::checked(params.get("note").map(String::as_str)) {
                        Ok(n) => n,
                        Err(e) => return Some(CliResponse::bad_request(e)),
                    }
                } else {
                    None
                };
                let result = match hirer_path.as_deref() {
                    Some(hirer) => k2_core::connections::connections_for_hirer(
                        &p,
                        hirer,
                        &action,
                        target.as_deref(),
                        rel_type.as_deref(),
                    ),
                    None => k2_core::connections::connections_for_actor(
                        &p,
                        &action,
                        target.as_deref(),
                        rel_type.as_deref(),
                        actor_is_privileged,
                    ),
                };
                match result {
                    Ok(body) => {
                        // On the hire's record, as its other steps are.
                        if let Some((_, instance)) = hired.as_ref() {
                            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
                            if v["success"] == serde_json::Value::Bool(true) && v.get("noop").is_none() {
                                let caller = params.get("project_id").cloned().unwrap_or_default();
                                crate::hire_placement::record(
                                    &caller,
                                    instance,
                                    crate::hire_placement::EVENT_CONNECT,
                                    &format!(
                                        "{} connected to {}",
                                        std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone()),
                                        target.as_deref().unwrap_or("")
                                    ),
                                );
                            }
                        }
                        // An add names the workspace whose connection it is
                        // (0.47.5): `k2 agent hire` checks it is the hire's.
                        let body = if action == "add" { with_workspace(&body, &p) } else { body };
                        // The note, once, to both agents of a NEW local
                        // connection (never on a noop or a remote add).
                        if let Some(n) = note.as_deref() {
                            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
                            if v["success"] == serde_json::Value::Bool(true) && v.get("noop").is_none() {
                                if let Some(id) = v["id"].as_str() {
                                    // A hirer's add for an agent it hired names the hirer.
                                    let hirer = hired.as_ref().and_then(|_| params.get("project_id")).map(String::as_str);
                                    crate::connection_note::deliver_for_relation_by(id, n, hirer, is_agent, actor_is_privileged);
                                }
                            }
                        }
                        // A7 / CA8: a remote add binds to the peer workspace
                        // when the peer answers (warn, never refuse).
                        let remote_target = target
                            .as_deref()
                            .filter(|t| k2_core::connections::is_remote_target(t));
                        if action == "add" && k2_core::federation::enabled() {
                            if let Some(t) = remote_target {
                                let mut v: serde_json::Value =
                                    serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
                                let extra =
                                    crate::federation_routes::bind_after_connection_add(&p, t);
                                if let (Some(obj), Some(ex)) = (v.as_object_mut(), extra.as_object())
                                {
                                    for (k, val) in ex {
                                        obj.insert(k.clone(), val.clone());
                                    }
                                    return Some(CliResponse::ok_json(v.to_string()));
                                }
                            }
                        }
                        if action == "list" && list_wants_users(params) {
                            match attach_people_users(body) {
                                Ok(with_users) => CliResponse::ok_json(with_users),
                                Err(e) => CliResponse::bad_request(e),
                            }
                        } else if action == "list" {
                            // WS-C1: "This workspace" first — the one roster's
                            // live rows. Additive; a failed read is `{error}`,
                            // never an empty list.
                            let session = params
                                .get(crate::caller_workspace::CELL_SESSION_KEY)
                                .map(String::as_str);
                            CliResponse::ok_json(crate::workspace_roster::attach_this_workspace(&body, &p, session))
                        } else {
                            CliResponse::ok_json(body)
                        }
                    }
                    Err(e) if e.starts_with(k2_core::connections::MANAGED_BY_LINK) => CliResponse {
                        status: "409 Conflict",
                        content_type: "application/json",
                        body: serde_json::json!({
                            "ok": false,
                            "error": {
                                "code": k2_core::connections::MANAGED_BY_LINK,
                                "hint": e.trim_start_matches(k2_core::connections::MANAGED_BY_LINK).trim_start_matches(':').trim(),
                            },
                        })
                        .to_string(),
                    },
                    Err(e) => {
                        // Teaching deny (toggle off for agent) → 403 so
                        // CLI maps to exit 3; other errors stay 400.
                        if e.contains("isn't allowed to create or remove connections")
                            || e.contains(k2_core::connections::CONNECTIONS_MUTATE_DENIED_HINT)
                        {
                            CliResponse {
                                status: "403 Forbidden",
                                content_type: "application/json",
                                body: serde_json::json!({
                                    "ok": false,
                                    "error": {
                                        "code": "agents_create_connections_disabled",
                                        "hint": e,
                                    }
                                })
                                .to_string(),
                            }
                        } else {
                            CliResponse::bad_request(e)
                        }
                    }
                }
            }
            Err(r) => r,
        },

        // Workspace States product surface retired: `/cli/states/*` routes
        // removed. `workspace_states` table + `projects.tier_id` remain in
        // the schema for migration/history only (no read/write product path).

        // ── Agent channel ops (status / done / reserve / release) ──
        "/cli/status" => match need_project(params) {
            Ok(p) => respond(k2_core::workspace::agent_channel::status(
                p,
                str_param(params, "agent"),
                str_param(params, "message"),
            )),
            Err(r) => r,
        },
        "/cli/done" => match need_project(params) {
            Ok(p) => respond(k2_core::workspace::agent_channel::done(
                p,
                str_param(params, "agent"),
                opt_param(params, "blocked"),
            )),
            Err(r) => r,
        },
        "/cli/reserve" => match need_project(params) {
            Ok(p) => respond(k2_core::workspace::agent_channel::reserve(
                p,
                str_param(params, "agent"),
                str_param(params, "paths"),
            )),
            Err(r) => r,
        },
        "/cli/release" => match need_project(params) {
            Ok(p) => respond(k2_core::workspace::agent_channel::release(
                p,
                str_param(params, "agent"),
                str_param(params, "paths"),
            )),
            Err(r) => r,
        },

        // ── Skill fan-out ───────────────────────────────────────────
        "/cli/skills/regenerate" => match need_project(params) {
            Ok(p) => respond(k2_core::skills::crud::regenerate_skills(p)),
            Err(r) => r,
        },

        // ── Activity feed ───────────────────────────────────────────
        "/cli/feed" => match need_project(params) {
            Ok(p) => {
                let limit = params
                    .get("limit")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(20);
                let agent = opt_param(params, "agent");

                let db = k2_core::db::shared();
                let conn = db.lock();

                let project_id: String = match conn.query_row(
                    "SELECT id FROM projects WHERE path = ?1",
                    rusqlite::params![p],
                    |row| row.get(0),
                ) {
                    Ok(id) => id,
                    Err(e) => {
                        return Some(CliResponse::bad_request(format!("Project not found: {}", e)))
                    }
                };

                let entries = match agent {
                    Some(agent_name) => k2_core::db::schema::ActivityFeedEntry::list_by_actor(
                        &conn, &project_id, &agent_name, limit,
                    ),
                    None => k2_core::db::schema::ActivityFeedEntry::list_by_project(
                        &conn, &project_id, limit, 0,
                    ),
                };

                match entries {
                    Ok(entries) => {
                        let items: Vec<serde_json::Value> = entries
                            .iter()
                            .map(|e| {
                                serde_json::json!({
                                    "id": e.id,
                                    "actor": e.actor,
                                    "type": e.event_type,
                                    "from": e.from_workspace,
                                    "to": e.to_workspace,
                                    "summary": e.summary,
                                    "at": e.created_at,
                                })
                            })
                            .collect();
                        CliResponse::ok_json(serde_json::json!({ "feed": items }).to_string())
                    }
                    Err(e) => CliResponse::bad_request(e.to_string()),
                }
            }
            Err(r) => r,
        },

        // ── AI-assisted commit (emit-only) ──────────────────────────
        // /cli/commit and /cli/commit-merge both emit HookEvent::CliAiCommit
        // — Tauri-side sink spawns the commit terminal. Daemon has no PTY
        // of its own to spawn, so emission is the whole job.
        "/cli/commit" | "/cli/commit-merge" => match need_project(params) {
            // A fenced agent's passport (request-bound or stamped): its
            // commit is its own, in its own terminal.
            Ok(_) if crate::agent_isolation::fenced_passport_refusal(Some(params), "the commit context").is_some() => {
                crate::agent_isolation::fenced_git_response("the commit context")
            }
            Ok(p) => {
                let include_merge = path == "/cli/commit-merge";
                let message = str_param(params, "message");
                let git_context = k2_core::git::gather_git_context(&p);
                let event_payload = serde_json::json!({
                    "projectPath": p,
                    "includeMerge": include_merge,
                    "message": message,
                    "gitContext": git_context,
                });
                k2_core::agent_hooks::emit(
                    k2_core::agent_hooks::HookEvent::CliAiCommit,
                    event_payload,
                );
                CliResponse::ok_json(
                    serde_json::json!({
                        "success": true,
                        "action": if include_merge { "commit-merge" } else { "commit" },
                        "note": concat!("AI commit terminal session will be launched by ", product_name!())
                    })
                    .to_string(),
                )
            }
            Err(r) => r,
        },

        // ── Per-project heartbeat schedule (distinct from per-agent) ─
        "/cli/heartbeat/schedule" => match need_project(params) {
            Ok(p) => {
                // A write (`mode=`) from a login below Admin is refused, as
                // for pause and resume (0.46.20); reading stays open.
                if opt_param(params, "mode").is_some() {
                    if let Some(r) = crate::heartbeat_other::login_write_refusal(path, params) {
                        return Some(r);
                    }
                }
                let db = k2_core::db::shared();
                let conn = db.lock();

                if let Some(mode) = opt_param(params, "mode") {
                    let schedule = opt_param(params, "schedule");

                    // GH#22/#23/#24 defense-in-depth: pre-0.40.41 CLIs
                    // misparsed `--help`/subcommand words as a schedule
                    // frequency and POSTed the junk here verbatim — this
                    // route wrote it into `projects` with success:true.
                    // The CLI is fixed, but stale CLIs in the field still
                    // hit this route: validate before touching the row so
                    // they get a loud 400 instead of a poisoned schedule.
                    if let Err(msg) =
                        validate_heartbeat_schedule_write(&mode, schedule.as_deref())
                    {
                        drop(conn);
                        CliResponse::bad_request(msg)
                    } else {
                        let hb_enabled = if mode == "off" { "0" } else { "1" };

                        let res = conn
                            .execute(
                                "UPDATE projects SET heartbeat_mode = ?1, heartbeat_schedule = ?2, heartbeat_enabled = ?3 WHERE path = ?4",
                                rusqlite::params![mode, schedule, hb_enabled, p],
                            )
                            .map(|_| ())
                            .map_err(|e| format!("DB update failed: {}", e));
                        drop(conn);

                        match res {
                            Ok(()) => {
                                // Nudge the Tauri side to refresh its
                                // launchd/cron installer via SyncProjects.
                                k2_core::agent_hooks::emit(
                                    k2_core::agent_hooks::HookEvent::SyncProjects,
                                    serde_json::Value::Null,
                                );
                                CliResponse::ok_json(
                                    serde_json::json!({
                                        "success": true,
                                        "mode": mode,
                                        "schedule": schedule,
                                    })
                                    .to_string(),
                                )
                            }
                            Err(e) => CliResponse::bad_request(e),
                        }
                    }
                } else {
                    let res = conn.query_row(
                        "SELECT heartbeat_mode, heartbeat_schedule, heartbeat_last_fire FROM projects WHERE path = ?1",
                        rusqlite::params![p],
                        |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, Option<String>>(2)?,
                            ))
                        },
                    );
                    drop(conn);
                    match res {
                        Ok((mode, schedule, last_fire)) => CliResponse::ok_json(
                            serde_json::json!({
                                "mode": mode,
                                "schedule": schedule,
                                "lastFire": last_fire,
                            })
                            .to_string(),
                        ),
                        Err(e) => CliResponse::bad_request(format!("Project not found: {}", e)),
                    }
                }
            }
            Err(r) => r,
        },

        // ── Hook diagnostic ─────────────────────────────────────────
        "/cli/hooks/status" => {
            let limit = params
                .get("limit")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(20)
                .min(50);
            let mut events: Vec<_> = k2_core::agent_hooks::get_recent_events();
            events.reverse();
            events.truncate(limit);
            let injections = k2_core::agent_hooks::check_hook_injections();
            // DA17: per CLI — installed events, the version the last install
            // pass detected, config_unreadable, last accepted event time.
            let last_report = crate::hook_install::last_report();
            let clis: serde_json::Map<String, serde_json::Value> = ["claude", "cursor", "gemini"]
                .iter()
                .map(|cli| {
                    let disk = &injections[*cli];
                    let pass = last_report
                        .as_ref()
                        .and_then(|r| r.clis.iter().find(|c| c.cli == *cli));
                    (
                        cli.to_string(),
                        serde_json::json!({
                            "path": disk["path"],
                            "installedEvents": disk["events"],
                            "detectedVersion": if *cli == "claude" {
                                last_report.as_ref().and_then(|r| r.claude_version.clone())
                            } else {
                                None
                            },
                            "eventSet": if *cli == "claude" {
                                last_report.as_ref().map(|r| r.claude_event_set)
                            } else {
                                None
                            },
                            "configUnreadable": disk["configUnreadable"],
                            "lastInstallState": pass.map(|c| &c.state),
                            "lastEventMs": crate::hook_ingest::last_event_ms(cli),
                        }),
                    )
                })
                .collect();
            let ingest = crate::hook_ingest::status_json();
            CliResponse::ok_json(
                serde_json::json!({
                    "port": k2_core::hook_config::get_port(),
                    "notify_script": k2_core::paths::k2_home_opt()
                        .map(|h| h.join("hooks/notify.sh").to_string_lossy().to_string())
                        .unwrap_or_default(),
                    // H7.1: scan per-CLI config files for notify.sh
                    // injection so `k2 hooks status` reports the
                    // full pipeline state (claude/cursor/gemini).
                    "injections": injections,
                    "clis": clis,
                    // DA14/A6: `ancestry` (macOS/Linux) or `conversation`
                    // (Windows: no pid walk, conversation id only).
                    "ownerCheck": ingest["ownerCheck"],
                    "totals": ingest["totals"],
                    "legacyPosts": ingest["legacyPosts"],
                    "sessions": ingest["sessions"],
                    "lastInstall": crate::hook_install::last_run_json(),
                    "recent_events": events,
                    "recent_events_cap": 50,
                })
                .to_string(),
            )
        }

        // P5.6: DB-as-source-of-truth replacement for the legacy
        // ~/.k2/heartbeat-projects.txt file. heartbeat.sh now calls
        // this once per cron tick and iterates the response, calling
        // /cli/scheduler-tick per project. Newline-delimited plain
        // text so bash can `while read` without a JSON parser.
        // Returns every project path with at least one enabled,
        // non-archived agent_heartbeats row — derived state, never
        // stale.
        "/cli/heartbeat/active-projects" => {
            CliResponse::ok_text(crate::triage::handle_active_projects())
        }

        // Reliability overhaul — tick-transport health for the UI.
        // `lastTickAt` is stamped by every scheduler tick of any source;
        // `lastOsTickAt` only by the OS job, `lastDaemonTickAt` only by
        // the daemon's own scans (HB9)
        // (scheduler_meta KV); a stale value while heartbeats are
        // enabled means the transport (launchd agent / crontab /
        // daemon) is not delivering ticks — the Settings page renders
        // a "heartbeat transport down since <t>" banner from this.
        // Daemon-wide status, so no project param (must precede the
        // project-scoped catch-all arm below).
        "/cli/heartbeat/scheduler-status" => {
            use k2_core::db::schema::SchedulerMeta;
            let (last_tick_at, last_os_tick_at, last_daemon_tick_at, enabled_count) = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let last = SchedulerMeta::get(&conn, SchedulerMeta::LAST_TICK_AT);
                let os = SchedulerMeta::get(&conn, SchedulerMeta::LAST_OS_TICK_AT);
                let daemon = SchedulerMeta::get(&conn, SchedulerMeta::LAST_DAEMON_TICK_AT);
                let count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM workspace_heartbeats \
                         WHERE enabled = 1 AND archived_at IS NULL",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                (last, os, daemon, count)
            };
            let stale_secs = last_tick_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds());
            // HB9: per-source tick stamps. S2 (HB12, HB15, W8): the daemon
            // ticks itself every 60 s (`ticker`); `transport` now says
            // whether an OLD OS tick job is left over (it is removed);
            // `wake` / `awake` say what the power layer really has
            // scheduled and held. `transportInstalled` and `wakeMode`
            // stay for old clients.
            let transport = k2_core::heartbeats::install::transport_state();
            let transport_ok =
                transport.state == k2_core::heartbeats::install::TransportState::Retired;
            let settings = k2_core::app_settings::load().wake_scheduler;
            let power = crate::power::power().status_json();
            let daemon_stale = last_daemon_tick_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds());
            CliResponse::ok_json(
                serde_json::json!({
                    "lastTickAt": last_tick_at,
                    "lastOsTickAt": last_os_tick_at,
                    "lastDaemonTickAt": last_daemon_tick_at,
                    "staleSecs": stale_secs,
                    "enabledCount": enabled_count,
                    "ticker": {
                        "source": "daemon",
                        "intervalSecs": 60,
                        "lastTickAt": last_daemon_tick_at,
                        "staleSecs": daemon_stale,
                    },
                    "transportInstalled": transport_ok,
                    "transport": transport,
                    "lastTransportRepair":
                        k2_core::heartbeats::install::last_transport_repair(),
                    "wakeMode": settings.mode,
                    "wakeForHeartbeats": settings.wake_wanted(),
                    "wakeOnBattery": settings.wake_on_battery,
                    "wake": power["wake"],
                    "awake": power["awake"],
                })
                .to_string(),
            )
        }

        // 0.40.48 host-aware Wake-Scheduler page: cross-project roster +
        // fires audit, daemon-wide (no project param — must precede the
        // project-scoped catch-all arm below, like scheduler-status).
        // These expose the same core functions the Tauri commands
        // `k2_heartbeat_list_all` / `k2_heartbeat_fires_list_all`
        // call in-process, so a remote client's Settings page can audit
        // THIS host's heartbeats instead of its own machine's. Read-only.
        "/cli/heartbeat/list-all" => {
            match k2_core::heartbeats::k2_heartbeat_list_all() {
                Ok(rows) => CliResponse::ok_json(crate::heartbeat_when::routes::augment_all(
                    serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_string()),
                )),
                Err(e) => CliResponse::bad_request(e),
            }
        }
        "/cli/heartbeat/fires-list-all" => {
            let limit = params.get("limit").and_then(|s| s.parse::<i64>().ok());
            match k2_core::heartbeats::k2_heartbeat_fires_list_all(limit) {
                Ok(rows) => CliResponse::ok_json(
                    serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_string()),
                ),
                Err(e) => CliResponse::bad_request(e),
            }
        }

        // ── Heartbeat CRUD + fires ──────────────────────────────────
        p if p.starts_with("/cli/heartbeat/") || p == "/cli/heartbeat-log" => {
            // prd-heartbeat-when-v1 §6: a job run's passport fires and reads
            // heartbeats, nothing else (and never its own check's).
            if let Some(r) = crate::heartbeat_when::routes::job_guard(p, params) {
                return Some(r);
            }
            match need_project(params) {
                Ok(pp) => {
                    // Pause / resume: people may name another workspace;
                    // an agent is refused with a card to ask (0.46.6).
                    if p == crate::heartbeat_other::ROUTE {
                        // Not for a reminder or the mail digest row, whose
                        // own verbs own their on/off.
                        if let Err(msg) = crate::heartbeat_routes::refuse_special_row(p, &pp, params) {
                            return Some(heartbeat_usage_response(&msg));
                        }
                        return Some(crate::heartbeat_other::route(params, &pp));
                    }
                    // The other writes: a login below Admin is refused, as
                    // for pause and resume (0.46.20).
                    if crate::heartbeat_other::LOGIN_ADMIN_WRITES.contains(&p) {
                        if let Some(r) = crate::heartbeat_other::login_write_refusal(p, params) {
                            return Some(r);
                        }
                    }
                    let pp = match heartbeat_workspace(params, pp) {
                        Ok(pp) => pp,
                        Err(r) => return Some(r),
                    };
                    // Wake-when heartbeats: `check`, an add or edit with a
                    // check, the `when` object on list and show, a purge.
                    if let Some(r) = crate::heartbeat_when::routes::intercept(p, &pp, params) {
                        return Some(r);
                    }
                    let result = if p == "/cli/heartbeat-log" {
                        crate::heartbeat_routes::dispatch_log(&pp, params)
                    } else {
                        crate::heartbeat_routes::dispatch_get(p, &pp, params)
                    };
                    match result {
                        Ok(body) => CliResponse::ok_json(body),
                        // AH13: an unknown name is a 404, never a success.
                        Err(msg) if k2_core::heartbeats::is_no_such_heartbeat(&msg) => {
                            crate::heartbeat_app_routes::no_such_heartbeat_response(&msg)
                        }
                        Err(msg) if msg.starts_with(crate::heartbeat_routes::USAGE_ERR_PREFIX) => {
                            heartbeat_usage_response(&msg)
                        }
                        Err(msg) => CliResponse::bad_request(msg),
                    }
                }
                Err(r) => r,
            }
        }

        // ── Phase 4 H1: daemon-side terminal IO ─────────────────────
        // Session-stream-aware read + write against daemon-owned
        // sessions. `id` is a SessionId UUID. See
        // `terminal_routes` for behavior details.
        "/cli/terminal/read" => crate::terminal_routes::handle_read(params),
        "/cli/terminal/write" => crate::terminal_routes::handle_write(params),

        // ── GH #8: daemon-side HITL detector + extractor ────────────
        // Read-only GET. Resolves the session's rendered screen (same
        // text as /cli/terminal/read), runs the regex fast-path, and
        // returns `{is_hitl, source, kind, questions}` for `talk`
        // auto-routing. Not in `post_allowed`, so no 405 guard needed.
        "/cli/terminal/classify" => crate::classify_routes::handle_classify(params),

        // ── Phase 2 Unit 3: terminal lifecycle GETs ─────────────────
        // Read-only inspection routes for the TerminalManager
        // singleton. Mutating siblings (create/kill/resize/...) are
        // POST routes in `main.rs` with method-gated handlers.
        "/cli/terminal/active-count" => {
            crate::terminal_lifecycle_routes::handle_active_count(params)
        }
        "/cli/terminal/foreground-cmd" => {
            crate::terminal_lifecycle_routes::handle_foreground_cmd(params)
        }
        "/cli/terminal/exists" => {
            crate::terminal_lifecycle_routes::handle_exists(params)
        }
        "/cli/terminal/get-grid" => {
            crate::terminal_lifecycle_routes::handle_get_grid(params)
        }
        "/cli/terminal/list-running" => {
            crate::terminal_lifecycle_routes::handle_list_running(params)
        }

        // ── Phase 4.5 I7: resize a live session ─────────────────────
        // Resizes both the PTY and the alacritty Term so the child
        // re-flows for the new dimensions. Called by Kessel's
        // ResizeObserver on DOM pane resize.
        "/cli/sessions/resize" => crate::terminal_routes::handle_sessions_resize(params),

        // 0.37.4 (Phase B): set a session's authoritative label.
        // Optional `lock` query param (default true) flips the
        // label_source to `Locked` so future PTY title events
        // can't override. Broadcasts `LabelChanged` to every WS
        // subscriber of this session — both windows of the same
        // workspace, the mobile companion, etc.
        //
        // Params: `id=<session-uuid>&label=<text>[&lock=true|false]`
        "/cli/sessions/label" => crate::terminal_routes::handle_sessions_label(params),

        // ── Phase 4 H3: daemon-side terminal spawn ──────────────────
        // Thin wrappers over `spawn::spawn_agent_session` (the same
        // helper /cli/sessions/spawn uses). Emits HookEvents so
        // attached UIs can react, matching the legacy Tauri
        // endpoint shape.
        "/cli/terminal/spawn" => match need_project(params) {
            Ok(p) => crate::terminal_routes::handle_terminal_spawn(params, &p),
            Err(r) => r,
        },
        "/cli/terminal/spawn-background" => match need_project(params) {
            Ok(p) => crate::terminal_routes::handle_terminal_spawn_background(params, &p),
            Err(r) => r,
        },

        // ── Phase 4 H4: companion cross-workspace enumeration ──────
        // Global session list + per-project summary. No project
        // param — these are intentionally cross-workspace (the
        // companion UI shows every workspace at once).
        "/cli/companion/sessions" => crate::companion_routes::handle_companion_sessions(params),
        "/cli/companion/projects-summary" => {
            crate::companion_routes::handle_companion_projects_summary(params)
        }

        // Look up a live session by agent_name across both legacy
        // session_map and v2_session_map. Used by the workspace
        // chat tab on mount to detect "is this agent already
        // running headless?" and pass attachAgentName to TerminalPane
        // so /cli/sessions/v2/spawn returns reused=true instead of
        // spawning a duplicate. Mirrors the role of
        // /cli/heartbeat/active-session, but keyed by agent_name
        // (heartbeats key by their own name).
        "/cli/sessions/lookup-by-agent" => {
            let agent = str_param(params, "agent");
            if agent.is_empty() {
                CliResponse::bad_request("Missing agent parameter")
            } else {
                let body = match crate::session_lookup::lookup_any(&agent) {
                    Some(live) => serde_json::json!({
                        "agentName": agent,
                        "sessionId": live.session_id().to_string(),
                        "sessionAlive": true,
                        "isV2": live.is_v2(),
                    }),
                    None => serde_json::json!({
                        "agentName": agent,
                        "sessionId": null,
                        "sessionAlive": false,
                        "isV2": false,
                    }),
                };
                CliResponse::ok_json(body.to_string())
            }
        }

        // 0.37.11 A9 phase 4a — every live session whose cwd is
        // under `path`. The renderer's `tabsStore.loadLayoutForWorkspace`
        // hits this BEFORE running `launchDefaultAgent` so a second
        // window opening the same workspace adopts the daemon's
        // existing PTYs instead of spawning duplicates.
        //
        // Returns JSON array; one object per live session:
        //   { sessionId, agentName, command, args, cwd, isV2 }
        //
        // Filter: `session_events::cwd_matches_workspace` (path boundary
        // plus the same longest registered project). A nested registered
        // project does not belong to its parent. Workspaces with `path`
        // that doesn't match any session return an empty array.
        "/cli/sessions/list-for-workspace" => {
            let path = str_param(params, "path");
            if path.is_empty() {
                CliResponse::bad_request("Missing path parameter")
            } else {
                // A failed load is not an empty registry. Empty paths would
                // make every longest-prefix match and return the nested
                // project's sessions. 500 instead of `[]`.
                let project_paths = match k2_core::db::read(k2_core::projects_ops::projects_list_on) {
                    Ok(rows) => rows.into_iter().map(|p| p.path).collect::<Vec<_>>(),
                    Err(e) => {
                        return Some(CliResponse::internal_error(format!(
                            "projects_list: {e}"
                        )));
                    }
                };
                let live = crate::session_lookup::snapshot_all();
                let mut out: Vec<serde_json::Value> = Vec::new();
                for (agent_name, session) in live {
                    let cwd = session.cwd();
                    if !crate::session_events::cwd_matches_workspace(
                        &cwd,
                        &path,
                        &project_paths,
                    ) {
                        continue;
                    }
                    let conversation_id = crate::v2_spawn::conversation_id_for_agent(
                        &agent_name,
                        &cwd,
                        session.command().as_deref(),
                        &session.args(),
                    );
                    let (kind, handle) = session_kind_and_handle(
                        &agent_name,
                        &cwd,
                        session.command().as_deref(),
                        conversation_id.as_deref(),
                    );
                    let mut row = serde_json::json!({
                        "sessionId": session.session_id().to_string(),
                        "agentName": agent_name,
                        "command": session.command(),
                        "args": session.args(),
                        "cwd": cwd,
                        "isV2": session.is_v2(),
                        "kind": kind,
                        "handle": handle,
                    });
                    if let Some(id) = conversation_id {
                        row["conversationId"] = serde_json::Value::String(id);
                    }
                    // k2 sidecar SC33: the daemon-seeded label, so reconcile
                    // and reconnect adopt paths title a sidecar by its name.
                    let label = session.0.label();
                    if !label.trim().is_empty() {
                        row["label"] = serde_json::Value::String(label.trim().to_string());
                        if matches!(
                            session.0.label_source(),
                            k2_core::terminal::LabelSource::Locked
                        ) {
                            row["labelLocked"] = serde_json::Value::Bool(true);
                        }
                    }
                    out.push(row);
                }
                CliResponse::ok_json(serde_json::to_string(&out).unwrap_or_else(|_| "[]".into()))
            }
        }

        // ── Onboarding (workspace-add three-option flow) ────────
        //
        // Logic lives in `k2_core::workspace::onboarding`; the
        // daemon owns the onboarding routes (Phase 2.5c moved the
        // command surface out of the legacy `k2_core::agents::*`
        // umbrella). Daemon exposes the four ops over HTTP so the
        // `k2 onboarding` CLI subcommand and any other headless
        // caller can drive the same flow as the Tauri
        // `WorkspaceOnboardingModal`.
        // Adopt + Start Fresh fire the workspace-regen bridge —
        // a no-op when the host hasn't registered a regen impl
        // (next Tauri launch picks up the staged PROJECT.md).
        "/cli/onboarding/scan" => match need_project(params) {
            Ok(p) => respond(Ok::<_, String>(
                k2_core::workspace::onboarding::scan_harness_files(&p),
            )),
            Err(r) => r,
        },
        "/cli/onboarding/adopt" => match need_project(params) {
            Ok(p) => {
                let source = str_param(params, "source");
                if source.is_empty() {
                    CliResponse::bad_request("Missing source parameter")
                } else {
                    match k2_core::workspace::onboarding::adopt_harness_as_project_md(
                        &p,
                        std::path::Path::new(&source),
                    ) {
                        Ok(outcome) => {
                            // Unit 7c: regen directly (workspace_regen
                            // bridge retired — body lives in k2-core).
                            k2_core::workspace::skill_regen::write_workspace_skill_file(&p);
                            respond(Ok::<_, String>(outcome))
                        }
                        Err(e) => CliResponse::bad_request(e),
                    }
                }
            }
            Err(r) => r,
        },
        "/cli/onboarding/skip" => match need_project(params) {
            Ok(p) => respond_unit(k2_core::workspace::onboarding::skip_harness_management(&p)),
            Err(r) => r,
        },
        "/cli/onboarding/start-fresh" => match need_project(params) {
            Ok(p) => {
                if let Err(e) = k2_core::workspace::onboarding::unskip_harness_management(&p) {
                    return Some(CliResponse::bad_request(e));
                }
                // Unit 7c: regen directly (bridge retired — body in core).
                k2_core::workspace::skill_regen::write_workspace_skill_file(&p);
                CliResponse::ok_json(r#"{"success":true}"#.to_string())
            }
            Err(r) => r,
        },

        // Note: `/cli/heartbeat/active-session` lives in
        // `heartbeat_routes::dispatch_get` (alongside the rest of the
        // heartbeat CRUD), reached via the `/cli/heartbeat/*` arm above.

        // ── Phase 2 Unit 6: filesystem (GET) ──────────────────────
        //
        // POST routes (mutations) live in main.rs's dispatcher;
        // these GETs use the query-string interface common to the
        // rest of /cli/*.
        "/cli/fs/info" => crate::fs_routes::handle_info(params),
        "/cli/fs/read-dir" => crate::fs_routes::handle_read_dir(params),
        "/cli/fs/read-file" => crate::fs_routes::handle_read_file(params),
        "/cli/fs/read-binary" => crate::fs_routes::handle_read_binary(params),
        "/cli/fs/clipboard-paths" => crate::fs_routes::handle_clipboard_paths(params),
        // File-viewer zip preview — central directory list (no extract).
        // GET-only; a stray POST hits the top-level 405 (not post_allowed).
        "/cli/fs/zip-list" => crate::fs_routes::handle_zip_list(params),
        // 0.40.22 — poll a server-side compress job (start = POST
        // /cli/fs/compress in the dispatcher).
        "/cli/fs/compress-status" => crate::fs_routes::handle_compress_status(params),
        // Poll a server-side extract job (start = POST /cli/fs/extract).
        "/cli/fs/extract-status" => crate::fs_routes::handle_extract_status(params),
        // 0.40.22 — ranged file read; the download-to-local stream loops it.
        "/cli/fs/read-range" => crate::fs_routes::handle_read_range(params),
        // R3 / files.stat: one path's kind, size and times.
        "/cli/fs/stat" => crate::fs_routes::handle_stat(params),
        // Thread file links: POST-only (the batch is a body).
        "/cli/fs/resolve-links" => CliResponse::method_not_allowed(),
        // `/cli/clone/pack-status` has its own gated arm in the dispatcher
        // (clone gate, prd-clone-carries-threads-and-vault-v1 CL4).

        // ── Phase 2 Unit 6: chat history (GET) ────────────────────
        "/cli/chat/list" => crate::chat_routes::handle_list(params),
        "/cli/sandbox/list" => crate::sandbox_chat_routes::handle_sandbox_list(params),
        "/cli/host-sessions/list" => crate::v1_host_sessions::handle_cli_host_sessions_list(params),
        "/cli/chat/storage-paths" => crate::chat_routes::handle_storage_paths(params),
        "/cli/chat/custom-names" => crate::chat_routes::handle_custom_names(params),
        "/cli/chat/pinned" => crate::chat_routes::handle_pinned(params),
        "/cli/chat/detect-active" => crate::chat_routes::handle_detect_active(params),
        "/cli/chat/discover-ide" => crate::chat_routes::handle_discover_ide(params),
        "/cli/chat/session-exists" => crate::chat_routes::handle_session_exists(params),
        "/cli/chat/session-path" => crate::chat_routes::handle_session_path(params),
        // POST-only. A GET must 405 here — a post_allowed arm alone
        // falls through this chain to 404 "route not found".
        "/cli/chat/continue-seed" => CliResponse::method_not_allowed(),
        "/cli/chat/release-names" => crate::chat_routes::handle_release_names(false, b""),

        // ── Phase 2 Unit 6: themes (GET) ──────────────────────────
        "/cli/themes/list" => crate::themes_routes::handle_list(params),
        "/cli/themes/get-dir" => crate::themes_routes::handle_get_dir(params),
        "/cli/themes/ensure-dir" => crate::themes_routes::handle_ensure_dir(params),

        // ── Phase 2 Unit 6: skill layers (GET) ────────────────────
        "/cli/skill-layers/list" => crate::skill_layers_routes::handle_list(params),
        "/cli/skill-layers/get-content" => {
            crate::skill_layers_routes::handle_get_content(params)
        }

        // ── Phase 2 Unit 6: review checklist (GET) ────────────────
        "/cli/review-checklist/read" => {
            crate::review_checklist_routes::handle_read(params)
        }

        // ── Phase 2 Unit 6: project config (GET) ──────────────────
        "/cli/project-config/get" => crate::project_config_routes::handle_get(params),
        "/cli/project-config/has-run-command" => {
            crate::project_config_routes::handle_has_run_command(params)
        }
        "/cli/project-config/run-command" => {
            crate::project_config_routes::handle_run_command(params)
        }

        // ── 0.38.7: What's New popup ──────────────────────────────
        //
        // GET /cli/whats_new                — returns WhatsNewCheck JSON
        //                                     (current, last_seen, has_new, content)
        // POST /cli/whats_new/mark_seen     — writes current version to state file
        // POST /cli/whats_new/reset         — clears state file (forces re-show)
        //
        // Daemon-side `env!("CARGO_PKG_VERSION")` is the truth source for
        // the current version; the bundled `WHATS_NEW.md` is embedded
        // into the binary at build time.
        "/cli/whats_new" => {
            let check = k2_core::whats_new::check_for_user(env!("CARGO_PKG_VERSION"));
            let body = serde_json::to_string(&check)
                .unwrap_or_else(|_| "{\"has_new\":false}".to_string());
            CliResponse::ok_json(body)
        }
        "/cli/whats_new/mark_seen" => {
            match k2_core::whats_new::write_last_seen(env!("CARGO_PKG_VERSION")) {
                Ok(()) => CliResponse::ok_json(format!(
                    r#"{{"success":true,"marked":"{}"}}"#,
                    env!("CARGO_PKG_VERSION")
                )),
                Err(e) => CliResponse::bad_request(format!("failed to write state: {e}")),
            }
        }
        "/cli/whats_new/reset" => {
            match k2_core::whats_new::clear_last_seen() {
                Ok(()) => CliResponse::ok_json(r#"{"success":true,"cleared":true}"#.to_string()),
                Err(e) => CliResponse::bad_request(format!("failed to clear state: {e}")),
            }
        }

        // ── Phase 2 Unit 5: Claude Auth (GET status only) ───────────
        //
        // The three mutating routes — refresh-now, install-scheduler,
        // uninstall-scheduler — are wired as explicit POST branches
        // in `main.rs` (mirrors how Unit 1 wired the POST companion
        // routes). Only the read-only status check goes through the
        // generic GET dispatch.
        "/cli/claude-auth/status" => crate::claude_auth_host::handle_status(),

        // Subscription windows. Read-only. Refresh is POST-only; a GET
        // of that path must 405, not fall through to 404.
        "/cli/usage/subscriptions" => crate::subscription_usage::handle_get(),
        "/cli/usage/subscriptions/refresh" => CliResponse::method_not_allowed(),

        // ── Phase 2 Unit 4: workspaces / focus-groups / sections /
        //                    layouts / timer / presets / window-state /
        //                    projects / git (GET endpoints) ─────────────
        // Workspace States routes retired (product feature removed).
        "/cli/workspaces/list" => crate::db_routes::handle_workspaces_list(params),
        "/cli/focus-groups/list" => crate::db_routes::handle_focus_groups_list(),
        "/cli/sections/list" => crate::db_routes::handle_sections_list(params),
        "/cli/workspace-layouts/load" => crate::db_routes::handle_layout_load(params),
        "/cli/workspace-layouts/load-all" => crate::db_routes::handle_layout_load_all(),
        // Layout writes are POST-only (`dispatch_unit4_post`). A GET twin
        // must 405, never write (split-view V15).
        "/cli/workspace-layouts/save" | "/cli/workspace-layouts/delete" => {
            CliResponse::method_not_allowed()
        }
        // 0.39.39 #676 — daemon-canonical tab titles read (GET).
        "/cli/workspace/tab-titles" => crate::db_routes::handle_tab_titles_list(params),
        "/cli/timer/entries-list" => crate::db_routes::handle_timer_entries_list(params),
        "/cli/timer/entries-export" => crate::db_routes::handle_timer_entries_export(params),
        "/cli/presets/list" => crate::db_routes::handle_presets_list(),
        // W6 (0.40.30) — one preset with its migration-0070 metadata.
        "/cli/presets/get" => crate::db_routes::handle_presets_get(params),
        "/cli/window-state/get" => crate::db_routes::handle_window_state_get(),
        "/cli/projects/list" => crate::project_icons::projects_list(params),
        // task #672 — canonical Active-set snapshot (GET).
        "/cli/projects/active" => crate::db_routes::handle_projects_active(),
        "/cli/projects/get-icon" => crate::project_icons::project_icon(params),
        "/cli/projects/get-editors" => crate::db_routes::handle_projects_get_editors(),
        "/cli/projects/get-all-editors" => crate::db_routes::handle_projects_get_all_editors(),
        // Git GETs — gix reads. Per F5, these can block the
        // accept loop on large repos. The dispatch is sync (matches
        // existing fs/* pattern). Acceptable today; if a slow handler
        // starves the accept loop in practice, lift to spawn_blocking
        // in main.rs via a `starts_with("/cli/git/")` GET arm.
        "/cli/git/info" => crate::git_routes::handle_git_info(params),
        "/cli/git/branches" => crate::git_routes::handle_git_branches(params),
        "/cli/git/worktrees" => crate::git_routes::handle_git_worktrees(params),
        "/cli/git/changes" => crate::git_routes::handle_git_changes(params),
        // Changes tab v1 (prd-changes-tab-v1): one snapshot for the tab.
        "/cli/git/snapshot" => crate::git_routes::handle_git_snapshot(params),
        // POST-only; the central guard 405s a GET first. Belt.
        "/cli/git/discard" => crate::git_routes::handle_git_discard(false, &[]),
        // C5: review notes list (owner token / Connect login). The POST
        // notes routes and open-changes are POST-only; belt 405s.
        "/cli/git/notes" => crate::git_notes_routes::handle_list(
            params,
            &crate::git_notes_routes::list_caller(),
        ),
        "/cli/git/notes/add"
        | "/cli/git/notes/update"
        | "/cli/git/notes/resolve"
        | "/cli/git/notes/delete"
        | "/cli/git/notes/send"
        | "/cli/git/open-changes"
        | "/cli/git/init" => CliResponse::method_not_allowed(),
        "/cli/git/diff-file" => crate::git_routes::handle_git_diff_file(params),
        "/cli/git/diff-summary" => crate::git_routes::handle_git_diff_summary(params),
        "/cli/git/diff-between" => crate::git_routes::handle_git_diff_between_branches(params),
        "/cli/git/file-at-ref" => crate::git_routes::handle_git_file_at_ref(params),
        "/cli/git/merge-status" => crate::git_routes::handle_git_merge_status(params),

        // ── Phase 2.1: Workspace inbox (read endpoints) ───────────
        // The default-list (`/cli/inbox`) and the explicit-list
        // (`/cli/inbox/list`) both route to the same handler — A22's
        // mock has `inbox` as the default verb that's equivalent to
        // `inbox list`. Empty `folder` param means top-level.
        "/cli/inbox" | "/cli/inbox/list" => crate::inbox_routes::handle_list(params),
        "/cli/inbox/count" => crate::inbox_routes::handle_count(params),
        "/cli/inbox/read" => crate::inbox_routes::handle_read(params),
        "/cli/inbox/folders" => crate::inbox_routes::handle_folders(params),
        "/cli/inbox/search" => crate::inbox_routes::handle_search(params),

        // ── Workspace knowledge base / brain map (read endpoints) ─
        // Index + note body + localhost-serve status. Mutations
        // (seed / serve on|off) are POST — see wiki_routes +
        // dispatcher post_allowed.
        "/cli/wiki/index" => crate::wiki_routes::handle_index(params),
        "/cli/wiki/note" => crate::wiki_routes::handle_note(params),
        "/cli/wiki/serve/status" | "/cli/wiki/status" => {
            crate::wiki_routes::handle_serve_status(params)
        }
        "/cli/wiki/location" => crate::wiki_routes::handle_location_get(params),

        // ── Phase 2.1: Glossary ──────────────────────────────────
        "/cli/glossary" | "/cli/glossary/list" => crate::inbox_routes::handle_glossary_list(),
        "/cli/glossary/get" => crate::inbox_routes::handle_glossary_get(params),

        _ => return None,
    };
    Some(resp)
}

// ── Route entries for permission cards (prd-agent-settings-cards-v1 §6.4,
// C15). These routes' floors live only in route_policy (and, for
// connections, the dispatcher's `actor_privileged` stamp), so each entry
// checks that floor again with the answerer's current role, then runs the
// route's own arm above. Card and Settings stay one door.

/// The workspace an agent's `/cli/connections` add or remove is for, when
/// its own `project=` claim (kept under
/// [`crate::caller_workspace::CLIENT_PROJECT_KEY`] before the stamp) names
/// another registered workspace (0.47.5). `own` is the agent's own path
/// (the stamped `project`), `hirer_id` its workspace id.
///
/// - No claim, its own workspace, or a folder that is no workspace (a
///   subfolder of its own): `Ok(None)`, the agent's own, as before.
/// - A workspace this agent hired, still a live member of the hire
///   (`hire::ledger::hired_by_agent`), and not an admin agent it may not
///   touch: `Ok(Some(path))`.
/// - Any other workspace: refused (403 `own_workspace_only`), never
///   silently made the agent's own connection.
fn connections_hire_target(
    params: &HashMap<String, String>,
    own: &str,
    hirer_id: &str,
) -> Result<Option<String>, CliResponse> {
    let Some(claim) = params
        .get(crate::caller_workspace::CLIENT_PROJECT_KEY)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let path = match crate::workspace_msg::resolve_workspace_detailed(claim) {
        crate::workspace_msg::WorkspaceResolve::Found(path) => path,
        _ => return Ok(None),
    };
    if path == own {
        return Ok(None);
    }
    let hired = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
            .is_some_and(|id| {
                k2_core::hire::ledger::hired_by_agent(&conn, hirer_id, &id)
                    && !crate::admin_agent::ordinary::withholds(hirer_id, &id)
            })
    };
    if hired {
        return Ok(Some(path));
    }
    Err(CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": "own_workspace_only",
                "hint": format!(
                    "an agent changes the connections of its own workspace or of an agent it hired, and {path} is neither; a person can do this for another workspace"
                ),
            },
        })
        .to_string(),
    })
}

#[cfg(test)]
#[path = "connections_hire_target_tests.rs"]
mod connections_hire_target_tests;

/// An add's answer with `workspace: {path}`, the workspace whose
/// connection it is. An answer that is not a JSON object is left as it is.
fn with_workspace(body: &str, path: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(mut v) if v.is_object() => {
            v["workspace"] = serde_json::json!({ "path": path });
            v.to_string()
        }
        _ => body.to_string(),
    }
}

fn entry_params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// `POST /cli/dns-manage {project, enable}` as `who` (Admin floor).
pub(crate) fn dns_manage_entry(who: &crate::permission::actions::Answerer, project_path: &str, enable: bool) -> CliResponse {
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/dns-manage") {
        return r;
    }
    let p = entry_params(&[("project", project_path), ("enable", if enable { "1" } else { "0" })]);
    dispatch("/cli/dns-manage", &p).unwrap_or_else(CliResponse::not_found)
}

/// `POST /cli/agents-create-connections {project, enable}` as `who`
/// (Admin floor).
pub(crate) fn connections_switch_entry(
    who: &crate::permission::actions::Answerer,
    project_path: &str,
    enable: bool,
) -> CliResponse {
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/agents-create-connections") {
        return r;
    }
    let p = entry_params(&[("project", project_path), ("enable", if enable { "1" } else { "0" })]);
    dispatch("/cli/agents-create-connections", &p).unwrap_or_else(CliResponse::not_found)
}

/// `POST /cli/connections {project, action:"add", target}` as `who`. The
/// route's own floor is Member; the add is privileged only for the owner
/// token or an Owner/Admin login (the dispatcher's `actor_privileged`
/// stamp, computed here the same way, never taken from a client).
pub(crate) fn connections_add_entry(
    who: &crate::permission::actions::Answerer,
    project_path: &str,
    target: &str,
    note: Option<&str>,
) -> CliResponse {
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/connections") {
        return r;
    }
    let privileged = crate::permission::actions::switches::owner_or_admin(who);
    let mut pairs = vec![
        ("project", project_path),
        ("action", "add"),
        ("target", target),
        ("actor_privileged", if privileged { "1" } else { "0" }),
    ];
    if let Some(n) = note {
        pairs.push(("note", n));
    }
    let p = entry_params(&pairs);
    dispatch("/cli/connections", &p).unwrap_or_else(CliResponse::not_found)
}

/// 0.39.39 (#675.3 + #675.4) — push the canonical review-queue +
/// review-detail change onto the `/cli/sessions/events` spine so the
/// renderer can drop the `/cli/agents/review-queue` poll (review-queue.ts)
/// AND the reviews+chats poll (ReviewPanel.tsx). ONE call emits BOTH a
/// `ReviewQueueChanged` (queue membership may have shifted) and a
/// `ReviewChanged` (this specific review's detail/checklist changed).
/// Best-effort: the broadcast `let _ =`-swallows the no-subscribers case.
pub(crate) fn emit_review_changed(workspace_path: &str, agent: Option<&str>) {
    use crate::session_events::{self, SessionEvent};
    let _ = session_events::emit(SessionEvent::ReviewQueueChanged {
        workspace_path: workspace_path.to_string(),
    });
    let _ = session_events::emit(SessionEvent::ReviewChanged {
        workspace_path: workspace_path.to_string(),
        agent: agent.map(|a| a.to_string()),
    });
}

/// B3a (sandbox) — set/clear the PER-WORKSPACE Anthropic API key (BYO key).
///
/// Body (JSON): `{"project": "<workspace path>", "key": "<api key>"}`. An
/// empty/whitespace `key` CLEARS the stored key. The path is resolved to a
/// `projects.id` server-side; an unregistered path fails LOUDLY.
///
/// The key is staged into a microVM-backed sandbox cell's guest env at spawn
/// (per-workspace scoping → right key → right cell). This handler NEVER logs
/// or echoes the key — the success body returns only `{ "success": true,
/// "keySet": <bool> }`. OWNER-gated + POST-gated at the dispatcher arm.
pub fn handle_set_workspace_api_key(body: &[u8]) -> crate::cli_response::CliResponse {
    use crate::cli_response::CliResponse;
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    // Accept either `project` or `project_path` for the workspace path.
    let project_path = v
        .get("project")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("project_path").and_then(|x| x.as_str()))
        .unwrap_or("")
        .to_string();
    // 0.47.1 (N6, the `workspace.api-key` card's form): `workspace` names
    // it by handle, id or path instead (the card knows the handle, not the
    // path).
    let named = v.get("workspace").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if project_path.is_empty() && named.is_none() {
        return CliResponse::bad_request("missing 'project' (workspace path)");
    }
    // `key` may be absent/empty → that CLEARS the stored key.
    let key = v.get("key").and_then(|x| x.as_str()).unwrap_or("").to_string();

    // Resolve path → projects.id (server-side; the body never supplies an id).
    let db = k2_core::db::shared();
    let project_id = match &named {
        Some(w) => crate::sidecar_routes::workspace_by_token(w).map(|ws| ws.id),
        None => {
            let conn = db.lock();
            k2_core::workspace::agent_identity::resolve_project_id(&conn, &project_path)
        }
    };
    let project_path = named.unwrap_or(project_path);
    let Some(project_id) = project_id else {
        return CliResponse::bad_request(format!(
            "workspace not registered: {project_path}"
        ));
    };

    match k2_core::workspace::settings::set_workspace_api_key(&project_id, &key) {
        // NEVER echo the key — only whether one is now set.
        Ok(()) => CliResponse::ok_json(
            serde_json::json!({ "success": true, "keySet": !key.trim().is_empty() })
                .to_string(),
        ),
        Err(e) => CliResponse::bad_request(e),
    }
}

// ─────────────────────────────────────────────────────────────────────
// P3a (sandbox / K2-as-a-server) — API-key auth tier management + /v1/ping.
// ─────────────────────────────────────────────────────────────────────

/// Shared truthy-env parse for the `/v1` gate flags: `1`/`true`/`yes`/`on`,
/// case-insensitive; anything else — including unset — is OFF. (Mirrors
/// `k2_core::federation::enabled`'s env-flag shape.)
fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

/// F3 gate split (prd-v1-api-completion §5): true iff the SANDBOX route
/// families of the `/v1/*` surface exist — `POST /v1/sandboxes`, the
/// `/v1/sandboxes/<id>/…` reads, and the workspace-scoped sandbox-session
/// routes under `/v1/w/<ws>/sessions…` — gated on the `K2_SANDBOX_API` env
/// flag. **Default OFF.** With it off those families 404 exactly like any
/// unknown `/v1` path (surface-absent; never a 405/409 oracle). Pre-split this
/// flag meant "the whole /v1 surface exists"; that role moved to `K2_API`
/// (see [`api_enabled`]), which this flag still implies for back-compat.
///
/// (The owner-gated `/cli/api-keys/*` MANAGEMENT routes are intentionally NOT
/// gated on this — the owner can pre-mint keys before flipping the external
/// surface live; minting is harmless while `/v1/*` is dark.)
pub(crate) fn sandbox_api_enabled() -> bool {
    env_truthy("K2_SANDBOX_API")
}

/// F3 gate split (prd-v1-api-completion §5): true iff the external `/v1/*`
/// surface EXISTS at all — auth tier, `/v1/ping`, `POST /v1/w/<ws>/message`.
/// Gated on the `K2_API` env flag OR (0.40.43 item 1c) the owner's persisted
/// `apiEnabled` app-setting, **default OFF**; with both off EVERY `/v1/*`
/// path 404s as if it didn't exist (the dispatcher consults this before
/// routing any `/v1/*` request), so the whole external surface is dark and
/// off is byte-identical to no surface.
///
/// 0.40.43 (1c): the settings leg reads the
/// [`k2_core::app_settings::api_enabled_setting`] runtime mirror — synced at
/// boot and after every `/cli/settings/{update,reset}` — and this function is
/// evaluated PER REQUEST, so flipping the Settings toggle takes effect with
/// NO daemon restart (the settings path deliberately skips the confirm+reboot
/// dialog). The env flag stays a valid force-on override for headless boxes
/// (a hosted box's systemd drop-in keeps working untouched).
///
/// BACK-COMPAT: the legacy `K2_SANDBOX_API` (which pre-split meant "the whole
/// /v1 surface") still implies the surface is on — existing Dedicated units
/// set only that var and must keep working. When the surface is enabled ONLY
/// via the legacy var, log a one-time deprecation info line.
pub(crate) fn api_enabled() -> bool {
    let via_new = env_truthy("K2_API");
    let via_legacy = sandbox_api_enabled();
    let via_setting = k2_core::app_settings::api_enabled_setting();
    if via_legacy && !via_new {
        static DEPRECATION_LOGGED: std::sync::Once = std::sync::Once::new();
        DEPRECATION_LOGGED.call_once(|| {
            k2_core::log_debug!(
                "[v1-api] INFO: /v1 surface enabled via legacy K2_SANDBOX_API only. \
                 Set K2_API=1 for the surface; K2_SANDBOX_API now narrows to the \
                 sandbox route families (F3 gate split)."
            );
        });
    }
    via_new || via_legacy || via_setting
}

/// F3 capability object:
/// `{"enabled": <bool>, "hostSessions": <bool>, "sandboxes": "microvm"|"none"}`.
/// `enabled` = the `/v1` surface exists ([`api_enabled`]); `hostSessions` =
/// the F1 non-sandboxed host-session family is served (PRD §5 — it ships
/// with the surface itself, no extra gate, so it equals `enabled`; kept as
/// its own key so clients never have to infer it); `sandboxes` = whether
/// THIS daemon can deliver a real microVM cell
/// ([`crate::v2_spawn::can_sandbox`] — the same source of truth the spawn
/// route's 409 refusal consults, so they can never diverge). Surfaced on the
/// UNAUTHENTICATED `/boot-status` (additive + forward-compatible like
/// `scopedHooks`; PROTOCOL not bumped) and echoed by `/v1/ping`. Nothing here
/// is sensitive: all three facts are already observable by probing `/v1`
/// routes (surface-404 vs 401, spawn 409 vs 200).
pub(crate) fn api_capability() -> serde_json::Value {
    serde_json::json!({
        "enabled": api_enabled(),
        "hostSessions": api_enabled(),
        "sandboxes": if crate::v2_spawn::can_sandbox() { "microvm" } else { "none" },
    })
}

/// OWNER-TIER (owner token OR Owner-role session — F4): mint a new API key.
/// Body (JSON): `{"label": "<tag>", "anthropicKey": "<sk-ant-…>"?}`. Returns
/// `{"id": "<uuid>", "key": "k2sk_…"}` — **the RAW key is returned exactly
/// ONCE here and is never recoverable afterward** (only its SHA-256 digest is
/// stored). The owner must surface it to the caller now. NEVER logs the raw
/// key or the anthropic key.
///
/// W5 (0.40.30, migration 0071) — ADDITIVE provider metadata (existing
/// request shapes keep working byte-identically):
/// - `"llmKey"` / `"llm_key"` — provider-neutral alias for the credential
///   (`anthropicKey` still accepted and takes precedence when both appear).
/// - `"provider"` — the credential's LLM provider. Validated against
///   [`k2_core::api_keys::LlmProvider`] and stored CANONICAL (`anthropic`,
///   `openai`, `google`, `xai`; aliases `gemini`/`grok` normalize). An
///   UNKNOWN value is a 400 (never stored — a typo'd provider would
///   otherwise fail closed at staging and boot the agent unauthenticated).
///   Absent/blank → NULL = anthropic (today's behavior).
/// - `"baseUrl"` / `"base_url"` — optional endpoint override, staged as
///   `OPENAI_BASE_URL` for openai keys; stored verbatim otherwise-unused.
///
/// `actor` is the dispatcher-resolved NON-secret acting identity
/// (`"owner-token"` or `"user:<name>"`, `api_key_manager_identity`) — the F4
/// audit trail: every mint is logged with who did it.
pub fn handle_api_key_create(body: &[u8], actor: &str) -> CliResponse {
    let v: serde_json::Value = match serde_json::from_slice(body) {
        // An empty body is allowed (no label, no anthropic key).
        Ok(v) => v,
        Err(_) if body.iter().all(|b| b.is_ascii_whitespace()) => serde_json::json!({}),
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let label = v.get("label").and_then(|x| x.as_str()).unwrap_or("");
    // P21: the p5 link key's label is K2's to give (`k2 postal link-p5`):
    // only that key may send `kind: "postal"` on the `/v1` door.
    if label.trim().to_ascii_lowercase().starts_with(k2_core::postal::LINK_LABEL_PREFIX) {
        return CliResponse::bad_request(format!(
            "labels starting {} are reserved for the p5 link key: run {} postal link-p5 <workspace>",
            k2_core::postal::LINK_LABEL_PREFIX,
            k2_core::cli_name!()
        ));
    }
    // PRD boot-status-ghost §5.1: `scope` picks the key family. Absent /
    // `owner` = today's key; `status` = a read-only status key for the
    // fleet monitor (full `/boot-status` only, no doors, no workspaces, no
    // LLM key — every other field is refused rather than silently dropped).
    // Anything else is 400.
    match v.get("scope") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::String(s)) if s == "owner" => {}
        Some(serde_json::Value::String(s)) if s == k2_core::api_keys::STATUS_SCOPE => {
            const STATUS_FORBIDDEN: &[&str] = &[
                "anthropicKey", "anthropic_key", "llmKey", "llm_key", "provider", "baseUrl", "base_url",
                "workspaces", "allowedWorkspaces", "allowed_workspaces", "capabilities", "caps", "allow",
                "deny", "hire",
            ];
            if let Some(bad) = STATUS_FORBIDDEN.iter().find(|k| v.get(**k).is_some_and(|x| !x.is_null())) {
                return CliResponse::bad_request(format!(
                    "a status key is read-only: it takes a label only (got {bad:?})"
                ));
            }
            return match k2_core::api_keys::create_status_key(label) {
                Ok((id, raw)) => {
                    k2_core::log_debug!("[api-keys] created status key {id} (label {label:?}) by {actor}");
                    CliResponse::ok_json(
                        serde_json::json!({ "id": id, "key": raw, "scope": k2_core::api_keys::STATUS_SCOPE })
                            .to_string(),
                    )
                }
                Err(e) => CliResponse::bad_request(e),
            };
        }
        Some(other) => {
            return CliResponse::bad_request(format!("unknown scope {other}; accepted: owner|status"));
        }
    }
    // Accept either `anthropicKey` (camel) or `anthropic_key` (snake) — plus
    // the W5 provider-neutral aliases `llmKey`/`llm_key` (the same stored
    // credential; the historical names win when both are present).
    let anthropic_key = v
        .get("anthropicKey")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("anthropic_key").and_then(|x| x.as_str()))
        .or_else(|| v.get("llmKey").and_then(|x| x.as_str()))
        .or_else(|| v.get("llm_key").and_then(|x| x.as_str()));

    // W5 — optional provider (validated + canonicalized; absent/blank → NULL
    // = anthropic). Reject-at-mint: a typo'd provider would silently fail
    // closed at STAGING time (nothing staged), so surface it here instead.
    let provider_raw = v.get("provider").and_then(|x| x.as_str()).unwrap_or("");
    let provider_canonical: Option<&'static str> = if provider_raw.trim().is_empty() {
        None
    } else {
        match k2_core::api_keys::LlmProvider::parse(provider_raw) {
            Some(p) => Some(p.canonical_name()),
            None => {
                return CliResponse::bad_request(format!(
                    "unknown provider {:?}; accepted: {}",
                    provider_raw.trim(),
                    k2_core::api_keys::LlmProvider::ACCEPTED,
                ))
            }
        }
    };
    // W5 — optional endpoint override (OPENAI_BASE_URL pass-through for
    // openai keys). Stored verbatim; blank → NULL.
    let base_url = v
        .get("baseUrl")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("base_url").and_then(|x| x.as_str()));

    // Sandbox v2 (PRD §G2 #4) — normalize the optional per-key WORKSPACE GRANT
    // from the body into the raw TEXT column stored by `create_api_key`.
    // Accepts `workspaces` (or `allowedWorkspaces`/`allowed_workspaces`) as
    // EITHER the string `"*"` (all) OR an array of slugs (`["ai","docs"]`).
    // ABSENT / unrecognized → `None`, which stores NULL → the minted key is
    // FAIL-CLOSED (reaches no workspace) until it is re-minted with a grant.
    let grant_val = v
        .get("workspaces")
        .or_else(|| v.get("allowedWorkspaces"))
        .or_else(|| v.get("allowed_workspaces"));
    let workspaces_grant: Option<String> = match grant_val {
        Some(serde_json::Value::String(s)) if s.trim() == "*" => Some("*".to_string()),
        Some(serde_json::Value::Array(a)) => {
            let slugs: Vec<String> = a
                .iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            // An empty/all-blank array stays None (fail-closed), never `[]`.
            if slugs.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&slugs).unwrap_or_default())
            }
        }
        _ => None,
    };

    // Phase 0 — capabilities. Accept either a structured `capabilities`
    // object (`hostSessions`/`canonicalMessage`/`sandboxes` bools) OR
    // `allow`/`deny` string arrays (CLI shape). Absent → new-key defaults
    // (host-sessions ON, canonical + sandboxes OFF — the wiki-chat recipe).
    let mut capabilities = match parse_create_capabilities(&v) {
        Ok(c) => c,
        Err(e) => return CliResponse::bad_request(e),
    };

    // 0.45.6 — the hire scope (prd-agent-hire-templates-v1 §5.2). A `hire`
    // object (or `true`) mints a key that may hire agents within the
    // normalized limits. A hire-only key: host-sessions turns OFF unless the
    // request named its doors (HT3). Needs the vault owner confirm for every
    // caller, owner token included (HT5/T18): agents can read the owner
    // token on disk, but they can't pass the confirm.
    let hire_req = v
        .get("hire")
        .filter(|h| !h.is_null() && h.as_bool() != Some(false))
        .cloned();
    let mut hire_json: Option<String> = None;
    let mut confirm_method: Option<String> = None;
    if let Some(h) = hire_req.as_ref() {
        let doors_named = v.get("capabilities").or_else(|| v.get("caps")).is_some() || v.get("allow").is_some();
        if !doors_named {
            capabilities.host_sessions = false;
        }
        capabilities.hire = true;
        let limits = match k2_core::hire::limits::HireLimits::from_request(h, capabilities.db) {
            Ok(l) => l,
            Err(e) => return crate::hire_routes::hire_error_response(&e),
        };
        let token = v.get("confirmToken").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty());
        match take_hire_mint_confirm(actor, token) {
            Ok(m) => confirm_method = Some(m),
            Err(resp) => {
                crate::hire_routes::audit("hire-key-mint", actor, "deny no-confirm");
                return resp;
            }
        }
        hire_json = Some(limits.to_json());
    }

    match k2_core::api_keys::create_api_key_ex(
        label,
        anthropic_key,
        workspaces_grant.as_deref(),
        provider_canonical,
        base_url,
        Some(capabilities),
        hire_json.as_deref(),
    ) {
        // The ONLY place the raw key is ever returned. Not logged — the audit
        // line carries the id + label + ACTOR only, never a secret.
        Ok((id, raw)) => {
            k2_core::log_debug!(
                "[api-keys] created key {id} (label {label:?}) caps={capabilities:?} by {actor}"
            );
            if hire_json.is_some() {
                let caller = if actor == "owner-token" {
                    k2_core::hire::HireCaller::Owner
                } else {
                    k2_core::hire::HireCaller::Login { username: actor.trim_start_matches("user:").to_string() }
                };
                {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    k2_core::hire::ledger::event(
                        &conn,
                        "hire-key-mint",
                        &caller,
                        None,
                        None,
                        None,
                        "ok",
                        None,
                        Some(&serde_json::json!({ "keyId": id, "label": label, "via": confirm_method })),
                    );
                }
                crate::hire_routes::audit("hire-key-mint", actor, &format!("ok {id} via {}", confirm_method.as_deref().unwrap_or("-")));
            }
            let mut out = serde_json::json!({
                "id": id,
                "key": raw,
                "capabilities": capabilities,
            });
            if let Some(h) = hire_json.as_deref() {
                out["hireLimits"] = serde_json::from_str(h).unwrap_or(serde_json::Value::Null);
            }
            CliResponse::ok_json(out.to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Take the one-use vault owner confirm for minting a hire key (action
/// `hire-key-mint`, 60 s). `actor` is the mint gate's identity
/// (`owner-token` | `user:<name>`). Returns the confirm method.
fn take_hire_mint_confirm(actor: &str, token: Option<&str>) -> Result<String, CliResponse> {
    take_hire_confirm(
        actor,
        token,
        concat!("a key that can hire agents needs a fresh owner confirm (Touch ID or your password): `", cli_name!(), " api-key create --hire …` asks for it, or Settings → Access → API Keys"),
    )
}

/// The same one-use `hire-key-mint` confirm, with the hint for a missing
/// token. Raising a hire key's App access limit takes it too (it widens
/// what the key's agents get, exactly like minting).
fn take_hire_confirm(actor: &str, token: Option<&str>, missing_hint: &str) -> Result<String, CliResponse> {
    let refuse = |code: &str, hint: &str| CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    };
    let stamp = if actor == "owner-token" {
        "owner".to_string()
    } else if let Some(u) = actor.strip_prefix("user:") {
        format!("connect:{u}")
    } else {
        return Err(refuse("owner_only", "only the server's owner mints keys"));
    };
    let Some(token) = token else {
        return Err(refuse("vault_confirm_required", missing_hint));
    };
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => {
            return Err(CliResponse {
                status: "503 Service Unavailable",
                content_type: "application/json",
                body: serde_json::json!({ "ok": false, "error": { "code": "vault_closed", "hint": format!("the vault isn't open ({}): {}", e.code, e.hint) } }).to_string(),
            })
        }
    };
    match vault.confirm.take(token, "hire-key-mint", None, &stamp) {
        Ok(k2_vault::HumanProof::Confirmed { method }) => Ok(method),
        _ => Err(refuse(
            "vault_confirm_required",
            "confirm again: a confirm works once, for minting a hire key, within 60 seconds",
        )),
    }
}

/// `POST /cli/api-keys/hire-ceiling` `{id, apps, confirmToken?}` — change a
/// hire key's App access limit (the `apps` part of its hire envelope; the
/// rest stays). Owner only (the dispatcher's `api_key_manager_identity`
/// gate: agent passports, Admin/Member logins and API keys never get
/// here). The new limit is validated like a mint (a real App, real rooms,
/// roles usable on that App). **Confirm rule:** a raise (any App, room or
/// role the old limit didn't cover) needs the same one-use owner confirm
/// as minting (`hire-key-mint`), owner token included — agents can read
/// the owner token, not pass the confirm. A lowering (or no change) needs
/// none, like disable/revoke: it only takes access away. `[]` = no App
/// access (hired agents get no App login).
pub fn handle_api_key_hire_ceiling(body: &[u8], actor: &str) -> CliResponse {
    use k2_core::hire::limits::{HireLimits, RoleShape};
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("Invalid JSON: {e}")),
    };
    let Some(obj) = v.as_object() else {
        return CliResponse::bad_request("body must be an object");
    };
    if let Some(k) = obj.keys().find(|k| !matches!(k.as_str(), "id" | "apps" | "confirmToken")) {
        return CliResponse::bad_request(format!("unknown field {k:?}"));
    }
    let id = obj.get("id").and_then(|x| x.as_str()).map(str::trim).unwrap_or("");
    if id.is_empty() {
        return CliResponse::bad_request("missing id");
    }
    let Some(apps_v) = obj.get("apps") else {
        return CliResponse::bad_request("missing apps (use [] for no App access)");
    };
    if !apps_v.is_array() {
        return CliResponse::bad_request("apps is a list (use [] for no App access)");
    }
    let Some(stored) = k2_core::api_keys::hire_limits_of_unrevoked(id) else {
        return crate::hire_routes::hire_error_response(&k2_core::hire::HireError::new(
            404,
            "not_found",
            "no live API key with that id can hire agents",
        ));
    };
    let Some(old) = HireLimits::parse_stored(Some(&stored)) else {
        return crate::hire_routes::hire_error_response(&k2_core::hire::HireError::new(
            409,
            "unreadable_limits",
            "this key's hire limits can't be read by this daemon: mint a new key and revoke this one",
        ));
    };
    let apps = match HireLimits::apps_from_value(apps_v) {
        Ok(a) => a,
        Err(e) => return crate::hire_routes::hire_error_response(&e),
    };
    let lookup = |app: &str, t: &str| RoleShape::lookup(app, t);
    let raise = !HireLimits::apps_within(&apps, &old.apps, &lookup);
    // 0.47.0: widening takes no confirm; the owner's role
    // decides (the dispatcher lets only the owner reach this route).
    let confirm_method: Option<String> = if raise { Some("owner-role".to_string()) } else { None };
    let new = HireLimits { apps, ..old };
    let new_json = new.to_json();
    match k2_core::api_keys::set_hire_limits(id, &stored, &new_json) {
        Ok(true) => {}
        Ok(false) => {
            return crate::hire_routes::hire_error_response(&k2_core::hire::HireError::new(
                409,
                "key_changed",
                "the key changed or was revoked while you edited it: reload and try again",
            ))
        }
        Err(e) => return CliResponse::internal_error(e),
    }
    let kind = if raise { "raise" } else { "lower" };
    let caller = if actor == "owner-token" {
        k2_core::hire::HireCaller::Owner
    } else {
        k2_core::hire::HireCaller::Login { username: actor.trim_start_matches("user:").to_string() }
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::hire::ledger::event(
            &conn,
            "hire-key-ceiling",
            &caller,
            None,
            None,
            None,
            "ok",
            None,
            Some(&serde_json::json!({ "keyId": id, "change": kind, "via": confirm_method, "apps": new.apps })),
        );
    }
    crate::hire_routes::audit(
        "hire-key-ceiling",
        actor,
        &format!("ok {id} {kind} via {}", confirm_method.as_deref().unwrap_or("-")),
    );
    CliResponse::ok_json(
        serde_json::json!({
            "id": id,
            "change": kind,
            "confirmed": confirm_method.is_some(),
            "hireLimits": serde_json::from_str::<serde_json::Value>(&new_json).unwrap_or(serde_json::Value::Null),
        })
        .to_string(),
    )
}

/// `GET /cli/api-keys/hire-ceiling-options` — the Apps, roles and rooms
/// Settings can offer for a hire key's App access limit. Owner only.
pub fn handle_api_key_hire_ceiling_options() -> CliResponse {
    match k2_core::hire::apps::ceiling_options() {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => crate::hire_routes::hire_error_response(&e),
    }
}

/// Phase 0 — normalize create-body capability fields into
/// [`k2_core::api_keys::ApiCapabilities`].
///
/// Precedence:
/// 1. Structured `capabilities` / `caps` object (bool fields; missing field
///    inherits from new-key defaults).
/// 2. Else `allow` / `deny` string arrays over the new-key base
///    ([`ApiCapabilities::from_allow_deny`]).
/// 3. Else new-key defaults (host-sessions only).
fn parse_create_capabilities(
    v: &serde_json::Value,
) -> Result<k2_core::api_keys::ApiCapabilities, String> {
    use k2_core::api_keys::ApiCapabilities;
    if let Some(obj) = v
        .get("capabilities")
        .or_else(|| v.get("caps"))
        .and_then(|x| x.as_object())
    {
        let base = ApiCapabilities::new_key_default();
        let bool_field = |keys: &[&str], default: bool| -> bool {
            for k in keys {
                if let Some(b) = obj.get(*k).and_then(|x| x.as_bool()) {
                    return b;
                }
            }
            default
        };
        return Ok(ApiCapabilities {
            host_sessions: bool_field(
                &["hostSessions", "host_sessions", "host-sessions"],
                base.host_sessions,
            ),
            canonical_message: bool_field(
                &["canonicalMessage", "canonical_message", "canonical-message"],
                base.canonical_message,
            ),
            sandboxes: bool_field(&["sandboxes", "sandbox"], base.sandboxes),
            db: bool_field(&["db", "sql", "database"], base.db),
            hire: false,
        });
    }
    let to_list = |key: &str| -> Option<Vec<String>> {
        v.get(key).and_then(|x| x.as_array()).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
    };
    // Also accept comma-joined strings for allow/deny (CLI may pass either).
    let to_list_or_csv = |key: &str| -> Option<Vec<String>> {
        if let Some(list) = to_list(key) {
            return Some(list);
        }
        v.get(key).and_then(|x| x.as_str()).map(|s| {
            s.split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
    };
    let allow = to_list_or_csv("allow");
    let deny = to_list_or_csv("deny");
    if allow.is_none() && deny.is_none() {
        return Ok(ApiCapabilities::new_key_default());
    }
    ApiCapabilities::from_allow_deny(
        ApiCapabilities::new_key_default(),
        allow.as_deref(),
        deny.as_deref(),
    )
}

/// OWNER-TIER (owner token OR Owner-role session — F4): revoke an API key by
/// id. Body (JSON): `{"id": "<uuid>"}`. Returns `{"success": <bool>}` —
/// `true` if a live key was just revoked, `false` for an unknown/
/// already-revoked id (idempotent). Revocation is immediate: the key fails
/// the `/v1/*` gate on its next use.
///
/// `actor` is the dispatcher-resolved NON-secret acting identity (F4 audit
/// trail); an actual revocation is logged with who did it.
pub fn handle_api_key_revoke(body: &[u8], actor: &str) -> CliResponse {
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if id.is_empty() {
        return CliResponse::bad_request("missing 'id'");
    }
    match k2_core::api_keys::revoke_api_key(&id) {
        Ok(success) => {
            // Only a REAL revocation is audit-logged (idempotent no-ops on an
            // unknown/already-revoked id aren't state changes).
            if success {
                k2_core::log_debug!("[api-keys] revoked key {id} by {actor}");
            }
            CliResponse::ok_json(serde_json::json!({ "success": success }).to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// OWNER-TIER: soft-disable (emergency kill, re-enableable). Body: `{"id":…}`.
pub fn handle_api_key_disable(body: &[u8], actor: &str) -> CliResponse {
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if id.is_empty() {
        return CliResponse::bad_request("missing 'id'");
    }
    match k2_core::api_keys::disable_api_key(&id) {
        Ok(success) => {
            if success {
                k2_core::log_debug!("[api-keys] disabled key {id} by {actor}");
            }
            CliResponse::ok_json(serde_json::json!({ "success": success }).to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// OWNER-TIER: clear soft-disable. Body: `{"id":…}`.
pub fn handle_api_key_enable(body: &[u8], actor: &str) -> CliResponse {
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if id.is_empty() {
        return CliResponse::bad_request("missing 'id'");
    }
    match k2_core::api_keys::enable_api_key(&id) {
        Ok(success) => {
            if success {
                k2_core::log_debug!("[api-keys] enabled key {id} by {actor}");
            }
            CliResponse::ok_json(serde_json::json!({ "success": success }).to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// OWNER-TIER (owner token OR Owner-role session — F4): list API keys as
/// redacted metadata. NEVER returns the raw key (unrecoverable) or the
/// anthropic key (only `anthropicKeySet`).
pub fn handle_api_key_list() -> CliResponse {
    match k2_core::api_keys::list_api_keys() {
        Ok(keys) => {
            let arr: Vec<serde_json::Value> = keys
                .into_iter()
                .map(|m| {
                    serde_json::json!({
                        "id": m.id,
                        "label": m.label,
                        "scope": m.scope,
                        "createdAt": m.created_at,
                        "revokedAt": m.revoked_at,
                        "disabledAt": m.disabled_at,
                        "keySet": m.key_set,
                        "anthropicKeySet": m.anthropic_key_set,
                        // Non-secret (slugs) — surface the raw workspace grant
                        // so the owner can audit which workspaces the key can
                        // address (null = fail-closed, no grant).
                        "allowedWorkspaces": m.allowed_workspaces,
                        // W5 (0071) — ADDITIVE non-secret provider metadata
                        // (null provider = anthropic default). Never the
                        // credential itself.
                        "provider": m.provider,
                        "baseUrl": m.base_url,
                        // Phase 0 — capability flags (not a secret).
                        "capabilities": m.capabilities,
                        // 0.45.6 — the hire envelope (null = no hire door)
                        // and the T19 back-compat flag.
                        "hireLimits": m.hire_limits,
                        "legacyNewWorkspace": m.legacy_new_workspace,
                    })
                })
                .collect();
            CliResponse::ok_json(serde_json::json!({ "keys": arr }).to_string())
        }
        Err(e) => CliResponse::internal_error(e),
    }
}

/// `GET /v1/ping` — the minimal P3a test route proving the auth tier resolves a
/// principal. `principal_id` is the caller's NON-secret identity (`"owner"` or
/// the API key's id). Carries no secret. F3 adds the `api` capability object
/// (same shape `/boot-status` advertises) so an authenticated caller can
/// feature-detect the sandbox tier without probing for 404s/409s.
pub fn handle_v1_ping(principal_id: &str) -> CliResponse {
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "principal": principal_id,
            "api": api_capability(),
        })
        .to_string(),
    )
}

// ── 0074 — nested-subdomain workspace attribution (claim / unclaim) ────

/// Resolve the `project` param (workspace PATH from the CLI's `$PROJECT`
/// context, or a `projects.id` from the renderer) to the canonical
/// project id. Attribution rows store the ID so they survive a folder
/// move/rename.
fn resolve_project_id(conn: &rusqlite::Connection, project: &str) -> Result<String, String> {
    conn.query_row(
        "SELECT id FROM projects WHERE path = ?1 OR id = ?1",
        rusqlite::params![project],
        |r| r.get(0),
    )
    .map_err(|_| format!("no registered workspace matches {project:?}"))
}

/// The workspace keys the nested-address claim and unclaim routes read.
const WORKSPACE_TARGET_KEYS: &[&str] = &["project", "project_path"];

/// `/cli/tunnel/subdomains/{claim,unclaim}` from a Member login that sends
/// a workspace key (`project=` / `project_path=`, whatever its value, so
/// this check and `need_project` never read it differently): 403
/// `admin_required`, with nothing read or written. Which workspace holds a
/// nested address is an Owner or Admin decision; the owner token and
/// Owner/Admin logins keep it. Agents never reach these routes (`token_ok`
/// refuses a passport): they use `/cli/publish/subdomain/*`, which stamps
/// their own workspace. A login on `/cli/publish/subdomain/{claim,unclaim}`
/// (no passport) is asked the same.
pub fn member_workspace_target_refusal(
    caller: &crate::label_owner::Caller,
    params: &HashMap<String, String>,
) -> Option<CliResponse> {
    if *caller != crate::label_owner::Caller::Member {
        return None;
    }
    let named = WORKSPACE_TARGET_KEYS.iter().any(|k| params.contains_key(*k));
    if !named {
        return None;
    }
    Some(CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "error": "admin_required: a Member login can't set which workspace holds a nested address",
            "code": "admin_required",
            "hint": format!(
                "An Owner or Admin manages workspace addresses. An agent claims its own with `{} publish subdomain claim <label>`.",
                k2_core::brand::CLI_NAME
            ),
        })
        .to_string(),
    })
}

/// POST /cli/tunnel/subdomains/claim — attribute a nested subdomain
/// label to the acting workspace (0074). `label` = the nested label
/// (e.g. `staging`); `project` = the workspace path (CLI) or project id
/// (renderer). Called by the `k2 publish subdomain create/point` stamp
/// seams AND the explicit `k2 publish subdomain claim` adopt verb — the
/// label need NOT be in the cached routing map yet (a freshly-created
/// label lands there on the next refresh tick; a claim of a
/// never-provisioned label is harmless, snapshot readers ignore it).
/// Emits `tunnel_subdomains_changed` so both UIs converge.
pub fn handle_subdomain_claim(params: &HashMap<String, String>) -> CliResponse {
    let label = str_param(params, "label");
    if label.trim().is_empty() {
        return CliResponse::bad_request("Missing label parameter".to_string());
    }
    // `skin` first so its 400 is unchanged; `meet`/`chat` after the
    // project resolves (an old same-workspace row may re-stamp).
    if k2_core::skin::is_reserved_nested_label(&label)
        && !k2_core::skin::is_grandfathered_reserved_label(&label)
    {
        return CliResponse::bad_request(k2_core::skin::reserved_nested_label_error(&label));
    }
    let project = match need_project(params) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = match resolve_project_id(&conn, &project) {
            Ok(id) => id,
            Err(e) => return CliResponse::bad_request(e),
        };
        if let Err(resp) = crate::label_owner::refuse_reserved_claim(&conn, &label, &id) {
            return resp;
        }
        id
    };
    // One owner per label: a label another workspace holds is refused
    // (409), unless an owner/admin asks for an explicit, audited transfer.
    let transfer = matches!(
        params.get("transfer").map(String::as_str),
        Some("1" | "true" | "on" | "yes")
    );
    if let Err(r) = crate::label_owner::claim_checked(&label, &project_id, None, transfer) {
        return r.into_response();
    }
    // Attribution changed while the routing map didn't — store() won't
    // fire, so emit the broadcast from THIS seam.
    crate::session_events::emit_tunnel_subdomains_changed();
    // A claim often follows a control-plane CREATE the cached map hasn't
    // seen yet (the snapshot ignores attributed-but-unmapped labels) —
    // nudge an immediate map re-pull so the new URL shows up without
    // waiting for the periodic poll. Best-effort: attribution + its emit
    // already landed above.
    nudge_subdomain_map_refresh();
    CliResponse::ok_json(
        serde_json::json!({
            "success": true,
            "label": label.trim().to_ascii_lowercase(),
            "projectId": project_id,
        })
        .to_string(),
    )
}

/// POST /cli/tunnel/subdomains/unclaim — drop a label's workspace
/// attribution (0074). Called by the `k2 publish subdomain rm` stamp
/// seam and the explicit `unclaim` verb. `removed:false` = the label
/// wasn't attributed (reported honestly, still a 200 — the desired end
/// state holds). Emits `tunnel_subdomains_changed` only when a row was
/// actually removed.
pub fn handle_subdomain_unclaim(params: &HashMap<String, String>) -> CliResponse {
    let label = str_param(params, "label");
    if label.trim().is_empty() {
        return CliResponse::bad_request("Missing label parameter".to_string());
    }
    // With `project`: release only that workspace's own label. Without
    // it: owner/admin only (dropping another workspace's attribution
    // would free its label for anyone to take).
    let project = params
        .get("project")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let removed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match project {
            Some(project) => {
                let project_id = match resolve_project_id(&conn, &project) {
                    Ok(id) => id,
                    Err(e) => return CliResponse::bad_request(e),
                };
                use k2_core::db::schema::SelfUnclaim;
                match k2_core::db::schema::SubdomainWorkspace::self_unclaim(
                    &conn,
                    &label,
                    &project_id,
                ) {
                    Ok(SelfUnclaim::Removed) => true,
                    Ok(SelfUnclaim::Absent) => false,
                    Ok(SelfUnclaim::Foreign { owner }) => {
                        let caller = crate::label_owner::current();
                        return crate::label_owner::owned_by_other(&conn, &label, &owner, &caller)
                            .into_response();
                    }
                    Err(e) => return CliResponse::bad_request(e.to_string()),
                }
            }
            None => {
                if !crate::label_owner::current().is_manager() {
                    return CliResponse {
                        status: "403 Forbidden",
                        content_type: "application/json",
                        body: serde_json::json!({
                            "error": "owner_only: unclaim without a workspace is owner/admin only; \
                                      pass project= to release your own label",
                        })
                        .to_string(),
                    };
                }
                match k2_core::db::schema::SubdomainWorkspace::unclaim(&conn, &label) {
                    Ok(removed) => removed,
                    Err(e) => return CliResponse::bad_request(e.to_string()),
                }
            }
        }
    };
    if removed {
        crate::session_events::emit_tunnel_subdomains_changed();
    }
    // The unclaim stamp follows a control-plane DELETE (`rm`) — nudge an
    // immediate map re-pull so the removed URL disappears without waiting
    // for the periodic poll. Best-effort; unconditional (even removed:false
    // — the control-plane row may be gone while no attribution existed).
    nudge_subdomain_map_refresh();
    CliResponse::ok_json(
        serde_json::json!({
            "success": true,
            "label": label.trim().to_ascii_lowercase(),
            "removed": removed,
        })
        .to_string(),
    )
}

/// POST /cli/tunnel/subdomains/refresh — pull the subdomain map from the
/// control plane NOW instead of waiting for the connector's periodic poll.
/// Called (best-effort) by the CLI right after a successful control-plane
/// `create`/`point`/`rm`, and by the claim/unclaim nudges, so freshly
/// published URLs appear in the UIs in realtime. Runs the SAME fetch the
/// periodic loop uses ([`k2_core::tunnel::subdomains::refresh_once`]); the
/// fetched map lands via `store()`, whose change-detect broadcasts
/// `tunnel_subdomains_changed` automatically — nothing is emitted here.
/// `changed:false` = the map was already current (e.g. a poll just ran).
pub fn handle_subdomain_refresh() -> CliResponse {
    let cfg = match k2_core::tunnel::config::load() {
        Ok(c) => c,
        Err(e) => return CliResponse::bad_request(e),
    };
    // Mirror the connector loop's gate: primary label + bearer token come
    // from the tunnel config; without both there is nothing to fetch.
    let primary = cfg.subdomain.trim().to_string();
    let token = cfg.token.trim().to_string();
    if primary.is_empty() || token.is_empty() {
        return CliResponse::bad_request("this server has no handle yet: choose one in Settings → Network → Server handle");
    }
    match k2_core::tunnel::subdomains::refresh_once(&primary, &token) {
        Ok((_, changed)) => CliResponse::ok_json(
            serde_json::json!({ "success": true, "changed": changed }).to_string(),
        ),
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Best-effort subdomain-map refresh after an attribution write. Never
/// fails the caller (the attribution + its emit already landed); a miss
/// just means the map converges on the next periodic poll. Runs on a
/// detached thread so a slow control plane can't stall the claim/unclaim
/// response (the broadcast fires from `store()` whenever the fetch lands).
fn nudge_subdomain_map_refresh() {
    // Test seam: count the nudge instead of touching the tunnel config or
    // the live network (no network in unit tests — push_routes precedent).
    #[cfg(test)]
    {
        test_refresh_nudges::bump();
    }
    #[cfg(not(test))]
    {
        std::thread::spawn(|| {
            let resp = handle_subdomain_refresh();
            if resp.status != "200 OK" {
                k2_core::log_debug!(
                    "[tunnel/subdomains] post-attribution refresh nudge skipped/failed \
                     (map converges on the next poll): {}",
                    resp.body
                );
            }
        });
    }
}

/// Test-only nudge counter for [`nudge_subdomain_map_refresh`].
#[cfg(test)]
pub(crate) mod test_refresh_nudges {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNT: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn bump() {
        COUNT.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn count() -> usize {
        COUNT.load(Ordering::SeqCst)
    }
}

/// GH#22/#23/#24 defense-in-depth: validate a `/cli/heartbeat/schedule`
/// write before it reaches `projects`. Pre-0.40.41 CLIs misparsed
/// `--help` (and bare subcommand words like "add"/"list"/"remove") on
/// heartbeat subcommands as a schedule frequency and POSTed the junk
/// here verbatim; the route wrote it with success:true. The CLI is
/// fixed separately, but stale CLIs in the field still hit this route —
/// reject anything outside the real vocabulary. `Err` carries the
/// CLI-facing message (rendered as a 400 by the caller).
fn validate_heartbeat_schedule_write(mode: &str, schedule: Option<&str>) -> Result<(), String> {
    const MODES: &str = r#""off" | "hourly" | "scheduled""#;
    const FREQUENCIES: &str = r#""daily" | "weekly" | "monthly" | "yearly""#;
    match mode {
        // "off" clears the schedule — nothing further to validate.
        "off" => Ok(()),
        "hourly" => {
            let raw = schedule.ok_or_else(|| {
                "Invalid schedule for mode \"hourly\": missing schedule param \
                 (JSON object with a numeric every_seconds)"
                    .to_string()
            })?;
            let parsed: serde_json::Value = serde_json::from_str(raw).map_err(|e| {
                format!("Invalid schedule for mode \"hourly\": not valid JSON ({e})")
            })?;
            if parsed.get("every_seconds").is_some_and(|v| v.is_number()) {
                Ok(())
            } else {
                Err(format!(
                    "Invalid schedule for mode \"hourly\": {raw:?} — \
                     JSON must carry a numeric every_seconds"
                ))
            }
        }
        "scheduled" => {
            let raw = schedule.ok_or_else(|| {
                format!(
                    "Invalid schedule for mode \"scheduled\": missing schedule param \
                     (JSON object with a frequency of {FREQUENCIES})"
                )
            })?;
            let parsed: serde_json::Value = serde_json::from_str(raw).map_err(|e| {
                format!("Invalid schedule for mode \"scheduled\": not valid JSON ({e})")
            })?;
            // Exactly the GH#22/#23/#24 junk vector: mode was always the
            // valid "scheduled", the frequency carried the garbage.
            match parsed.get("frequency").and_then(|v| v.as_str()) {
                Some(f) if matches!(f, "daily" | "weekly" | "monthly" | "yearly") => Ok(()),
                Some(f) => Err(format!(
                    "Invalid schedule frequency {f:?}: must be one of {FREQUENCIES}"
                )),
                None => Err(format!(
                    "Invalid schedule for mode \"scheduled\": {raw:?} — \
                     JSON must carry a string frequency (one of {FREQUENCIES})"
                )),
            }
        }
        other => Err(format!(
            "Invalid heartbeat mode {other:?}: must be one of {MODES}"
        )),
    }
}

#[cfg(test)]
mod heartbeat_schedule_validation_tests {
    use super::validate_heartbeat_schedule_write as validate;

    /// The real vocabulary passes: off (no schedule needed), hourly with
    /// a numeric every_seconds, scheduled with each of the four valid
    /// frequencies.
    #[test]
    fn accepts_the_real_vocabulary() {
        assert_eq!(validate("off", None), Ok(()));
        // "off" ignores whatever schedule tags along.
        assert_eq!(validate("off", Some("anything")), Ok(()));
        assert_eq!(
            validate("hourly", Some(r#"{"start":"00:00","end":"23:59","every_seconds":300}"#)),
            Ok(())
        );
        for freq in ["daily", "weekly", "monthly", "yearly"] {
            assert_eq!(
                validate("scheduled", Some(&format!(r#"{{"frequency":"{freq}","time":"09:00"}}"#))),
                Ok(()),
                "frequency {freq:?} must be accepted"
            );
        }
    }

    /// GH#22/#23/#24: junk modes from stale CLIs (misparsed flags and
    /// subcommand words) are rejected, and the message names both the
    /// offending value and the allowed set.
    #[test]
    fn rejects_junk_modes_from_stale_clis() {
        for junk in ["--help", "add", "list", "remove", ""] {
            let err = validate(junk, None).expect_err(&format!("mode {junk:?} must be rejected"));
            assert!(err.contains(&format!("{junk:?}")), "error must name the value: {err}");
            assert!(
                err.contains(r#""off" | "hourly" | "scheduled""#),
                "error must list the allowed modes: {err}"
            );
        }
    }

    /// GH#22/#23/#24: the exact junk vector — mode was the valid
    /// "scheduled" but the frequency carried garbage. Missing schedule,
    /// malformed JSON, missing frequency, and out-of-vocabulary
    /// frequency all reject.
    #[test]
    fn rejects_junk_scheduled_frequencies() {
        assert!(validate("scheduled", None).is_err(), "missing schedule must reject");
        assert!(
            validate("scheduled", Some("--help")).is_err(),
            "non-JSON schedule must reject"
        );
        assert!(
            validate("scheduled", Some(r#"{"time":"09:00"}"#)).is_err(),
            "missing frequency must reject"
        );
        assert!(
            validate("scheduled", Some(r#"{"frequency":42}"#)).is_err(),
            "non-string frequency must reject"
        );
        for junk in ["--help", "add", "list", "remove", "fortnightly"] {
            let err = validate("scheduled", Some(&format!(r#"{{"frequency":"{junk}"}}"#)))
                .expect_err(&format!("frequency {junk:?} must be rejected"));
            assert!(err.contains(&format!("{junk:?}")), "error must name the value: {err}");
            assert!(
                err.contains(r#""daily" | "weekly" | "monthly" | "yearly""#),
                "error must list the allowed frequencies: {err}"
            );
        }
    }

    /// hourly requires a JSON schedule with a numeric every_seconds.
    #[test]
    fn rejects_hourly_without_numeric_every_seconds() {
        assert!(validate("hourly", None).is_err(), "missing schedule must reject");
        assert!(validate("hourly", Some("not json")).is_err(), "non-JSON must reject");
        assert!(
            validate("hourly", Some(r#"{"start":"00:00"}"#)).is_err(),
            "missing every_seconds must reject"
        );
        assert!(
            validate("hourly", Some(r#"{"every_seconds":"300"}"#)).is_err(),
            "string every_seconds must reject"
        );
    }
}

#[cfg(test)]
mod api_key_route_tests {
    use super::*;
    use k2_core::test_env::EnvVar;

    // The env-mutating gate tests in this module (`K2_API` /
    // `K2_SANDBOX_API` are process-wide) hold the ONE shared env lock for
    // their whole duration; each `EnvVar` guard restores the previous value
    // on drop (LIFO), even on panic.

    /// The `K2_SANDBOX_API` flag defaults OFF and only the canonical truthy
    /// values flip it on (serialized via the shared env lock to avoid racing
    /// other env-mutating tests).
    #[test]
    fn sandbox_api_flag_defaults_off() {
        let _env = crate::test_support::lock_home();
        let _sbx = EnvVar::remove("K2_SANDBOX_API");
        assert!(!sandbox_api_enabled(), "K2_SANDBOX_API must default OFF");
        let _sbx = EnvVar::set("K2_SANDBOX_API", "1");
        assert!(sandbox_api_enabled(), "K2_SANDBOX_API=1 enables");
        let _sbx = EnvVar::set("K2_SANDBOX_API", "off");
        assert!(!sandbox_api_enabled(), "K2_SANDBOX_API=off disables");
        let _sbx = EnvVar::set("K2_SANDBOX_API", "true");
        assert!(sandbox_api_enabled(), "K2_SANDBOX_API=true enables");
    }

    /// F3 gate split: `api_enabled()` = `K2_API` truthy OR the legacy
    /// `K2_SANDBOX_API` (back-compat implies) OR (0.40.43 1c) the persisted
    /// `apiEnabled` setting's runtime mirror, default OFF; the capability
    /// object mirrors it and reports `sandboxes` from `can_sandbox()`.
    #[test]
    fn api_enabled_combos_and_capability_shape() {
        // Hold the ONE shared env lock for the whole test. It also covers the
        // settings-mirror leg below: that shares process state
        // (`app_settings::API_SETTING_ENABLED`) with the settings_routes
        // tests, which serialize on this lock via with_temp_home, so a
        // parallel settings test's transient mirror flip cannot race the
        // default-OFF assertions here.
        let _env = crate::test_support::lock_home();
        // Defensive: a previously-failed test could leak the mirror ON.
        k2_core::app_settings::set_api_enabled(false);

        // Both env flags unset + setting off → surface dark.
        let _api = EnvVar::remove("K2_API");
        let _sbx = EnvVar::remove("K2_SANDBOX_API");
        assert!(!api_enabled(), "K2_API must default OFF");
        assert_eq!(api_capability()["enabled"], serde_json::json!(false));

        // 0.40.43 (1c): the persisted-setting mirror alone turns the surface
        // on — the no-restart Settings-toggle path — and back off. Env flags
        // stay unset throughout, proving the OR's third leg is independent.
        k2_core::app_settings::set_api_enabled(true);
        assert!(api_enabled(), "apiEnabled setting alone must enable the surface");
        assert!(
            !sandbox_api_enabled(),
            "…without implying the sandbox gate (setting maps to K2_API, not K2_SANDBOX_API)"
        );
        assert_eq!(api_capability()["enabled"], serde_json::json!(true));
        k2_core::app_settings::set_api_enabled(false);
        assert!(!api_enabled(), "apiEnabled setting OFF must go dark again");

        // K2_API alone turns the surface on.
        let _api = EnvVar::set("K2_API", "1");
        assert!(api_enabled(), "K2_API=1 enables the surface");
        assert!(!sandbox_api_enabled(), "…without implying the sandbox gate");

        // Legacy K2_SANDBOX_API alone still implies the surface (back-compat).
        let _api = EnvVar::remove("K2_API");
        let _sbx = EnvVar::set("K2_SANDBOX_API", "true");
        assert!(api_enabled(), "legacy K2_SANDBOX_API=true implies K2_API");

        // Falsy values never enable.
        let _api = EnvVar::set("K2_API", "0");
        let _sbx = EnvVar::set("K2_SANDBOX_API", "off");
        assert!(!api_enabled(), "falsy values must not enable the surface");

        // Capability object shape: enabled + hostSessions bools (hostSessions
        // ships with the surface — F1) + sandboxes tier string from
        // can_sandbox() (on a mac/feature-off test build that is "none").
        let _api = EnvVar::set("K2_API", "1");
        let cap = api_capability();
        assert_eq!(cap["enabled"], serde_json::json!(true));
        assert_eq!(
            cap["hostSessions"],
            serde_json::json!(true),
            "hostSessions ships with the surface gate (F1); got {cap}"
        );
        let expect_tier = if crate::v2_spawn::can_sandbox() { "microvm" } else { "none" };
        assert_eq!(cap["sandboxes"], serde_json::json!(expect_tier));
        assert_eq!(
            cap.as_object().map(|o| o.len()),
            Some(3),
            "capability object is FROZEN wire shape: exactly enabled+hostSessions+sandboxes; got {cap}"
        );
    }

    /// create → list shows the key (redacted); revoke flips it; the create
    /// response carries the raw key but list NEVER does, nor the anthropic key.
    #[test]
    fn create_list_revoke_route_round_trip_redacts_secrets() {
        let secret = "sk-ant-route-secret-qqq";
        let body = serde_json::json!({ "label": "route-test", "anthropicKey": secret })
            .to_string();
        let resp = handle_api_key_create(body.as_bytes(), "owner-token");
        assert_eq!(resp.status, "200 OK");
        let created: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        let id = created["id"].as_str().expect("id").to_string();
        let raw = created["key"].as_str().expect("raw key").to_string();
        assert!(raw.starts_with("k2sk_"));

        // List: present, redacted, and NEITHER secret leaks.
        let list = handle_api_key_list();
        assert_eq!(list.status, "200 OK");
        assert!(list.body.contains(&id), "list includes the id");
        assert!(!list.body.contains(secret), "list must not leak the anthropic key");
        let raw_body = raw.strip_prefix("k2sk_").unwrap();
        assert!(!list.body.contains(raw_body), "list must not leak the raw key");
        let parsed: serde_json::Value = serde_json::from_str(&list.body).expect("json");
        let mine = parsed["keys"].as_array().unwrap().iter()
            .find(|k| k["id"] == serde_json::json!(id)).expect("our key");
        assert_eq!(mine["anthropicKeySet"], serde_json::json!(true));
        assert_eq!(mine["revokedAt"], serde_json::Value::Null);

        // Revoke → success true; second revoke → false (idempotent).
        let rev = handle_api_key_revoke(
            serde_json::json!({ "id": id }).to_string().as_bytes(),
            "owner-token",
        );
        assert_eq!(rev.status, "200 OK");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&rev.body).unwrap()["success"],
            serde_json::json!(true),
        );
        let rev2 = handle_api_key_revoke(
            serde_json::json!({ "id": id }).to_string().as_bytes(),
            "owner-token",
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&rev2.body).unwrap()["success"],
            serde_json::json!(false),
        );
    }

    #[test]
    fn revoke_missing_id_is_bad_request() {
        let resp = handle_api_key_revoke(b"{}", "owner-token");
        assert_eq!(resp.status, "400 Bad Request");
    }

    /// W5 — ADDITIVE provider fields on create/list: a provider'd create
    /// round-trips (canonicalized), the `llmKey` alias stores the credential,
    /// and a legacy provider-less create keeps working with null metadata.
    #[test]
    fn create_with_provider_round_trips_additively() {
        let secret = "sk-oai-route-secret-w5";
        // Aliased spellings: `llmKey` + alias provider `gemini` (→ google).
        let body = serde_json::json!({
            "label": "route-w5-google",
            "llmKey": secret,
            "provider": "Gemini",
        })
        .to_string();
        let resp = handle_api_key_create(body.as_bytes(), "owner-token");
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let id = serde_json::from_str::<serde_json::Value>(&resp.body).unwrap()["id"]
            .as_str()
            .expect("id")
            .to_string();

        // openai + baseUrl round trip.
        let body = serde_json::json!({
            "label": "route-w5-openai",
            "anthropicKey": secret,
            "provider": "openai",
            "baseUrl": "https://oai.example/v1",
        })
        .to_string();
        let resp = handle_api_key_create(body.as_bytes(), "owner-token");
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let id_oai = serde_json::from_str::<serde_json::Value>(&resp.body).unwrap()["id"]
            .as_str()
            .expect("id")
            .to_string();

        let list = handle_api_key_list();
        assert_eq!(list.status, "200 OK");
        assert!(!list.body.contains(secret), "list must never leak the credential");
        let parsed: serde_json::Value = serde_json::from_str(&list.body).expect("json");
        let keys = parsed["keys"].as_array().expect("keys");
        let google = keys.iter().find(|k| k["id"] == serde_json::json!(id)).expect("google key");
        assert_eq!(
            google["provider"],
            serde_json::json!("google"),
            "alias gemini canonicalizes to google; got {google}"
        );
        assert_eq!(google["baseUrl"], serde_json::Value::Null);
        assert_eq!(google["anthropicKeySet"], serde_json::json!(true), "llmKey alias stored");
        let oai = keys.iter().find(|k| k["id"] == serde_json::json!(id_oai)).expect("oai key");
        assert_eq!(oai["provider"], serde_json::json!("openai"));
        assert_eq!(oai["baseUrl"], serde_json::json!("https://oai.example/v1"));

        // FROZEN-SHAPE guard: the legacy provider-less body still mints, and
        // its listed metadata is null (= anthropic default at staging).
        let resp = handle_api_key_create(
            serde_json::json!({ "label": "route-w5-legacy" }).to_string().as_bytes(),
            "owner-token",
        );
        assert_eq!(resp.status, "200 OK", "legacy shape must keep working");
        let id_legacy = serde_json::from_str::<serde_json::Value>(&resp.body).unwrap()["id"]
            .as_str()
            .expect("id")
            .to_string();
        let list = handle_api_key_list();
        let parsed: serde_json::Value = serde_json::from_str(&list.body).expect("json");
        let legacy = parsed["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["id"] == serde_json::json!(id_legacy))
            .expect("legacy key")
            .clone();
        assert_eq!(legacy["provider"], serde_json::Value::Null);
        assert_eq!(legacy["baseUrl"], serde_json::Value::Null);
    }

    /// W5 — an UNKNOWN provider is rejected at mint (400, nothing stored):
    /// a typo would otherwise fail closed at staging and boot the agent
    /// credential-less with no visible error.
    #[test]
    fn create_with_unknown_provider_is_bad_request() {
        let body = serde_json::json!({
            "label": "route-w5-badprov",
            "provider": "azure-openai",
        })
        .to_string();
        let resp = handle_api_key_create(body.as_bytes(), "owner-token");
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(
            resp.body.contains("unknown provider") && resp.body.contains("anthropic"),
            "error names the accepted set; body={}",
            resp.body
        );
        // Nothing minted.
        let list = handle_api_key_list();
        assert!(
            !list.body.contains("route-w5-badprov"),
            "a rejected create must not mint a row"
        );
    }

    /// Phase 0 — create defaults host-sessions only; allow/deny + structured
    /// capabilities round-trip through list.
    #[test]
    fn create_capabilities_defaults_and_allow_deny() {
        // Default (no flags) → host-sessions only (wiki-chat recipe).
        let resp = handle_api_key_create(
            serde_json::json!({ "label": "cap-default" }).to_string().as_bytes(),
            "owner-token",
        );
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let created: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(created["capabilities"]["hostSessions"], serde_json::json!(true));
        assert_eq!(
            created["capabilities"]["canonicalMessage"],
            serde_json::json!(false)
        );
        assert_eq!(created["capabilities"]["sandboxes"], serde_json::json!(false));
        let id_default = created["id"].as_str().expect("id").to_string();

        // --allow host-sessions,canonical-message,sandboxes → all on.
        let resp = handle_api_key_create(
            serde_json::json!({
                "label": "cap-all",
                "allow": ["host-sessions", "canonical-message", "sandboxes"],
            })
            .to_string()
            .as_bytes(),
            "owner-token",
        );
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let created: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(created["capabilities"]["hostSessions"], serde_json::json!(true));
        assert_eq!(
            created["capabilities"]["canonicalMessage"],
            serde_json::json!(true)
        );
        assert_eq!(created["capabilities"]["sandboxes"], serde_json::json!(true));
        let id_all = created["id"].as_str().expect("id").to_string();

        // Structured object can pin sandboxes-only (wiki shouldn't, but API can).
        let resp = handle_api_key_create(
            serde_json::json!({
                "label": "cap-struct",
                "capabilities": {
                    "hostSessions": false,
                    "canonicalMessage": false,
                    "sandboxes": true,
                },
            })
            .to_string()
            .as_bytes(),
            "owner-token",
        );
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let id_struct = serde_json::from_str::<serde_json::Value>(&resp.body).unwrap()["id"]
            .as_str()
            .expect("id")
            .to_string();

        // Unknown allow token → 400, nothing minted.
        let resp = handle_api_key_create(
            serde_json::json!({
                "label": "cap-bad",
                "allow": ["rce"],
            })
            .to_string()
            .as_bytes(),
            "owner-token",
        );
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(resp.body.contains("unknown capability"), "body={}", resp.body);

        let list = handle_api_key_list();
        assert_eq!(list.status, "200 OK");
        let parsed: serde_json::Value = serde_json::from_str(&list.body).expect("json");
        let keys = parsed["keys"].as_array().expect("keys");
        let d = keys
            .iter()
            .find(|k| k["id"] == serde_json::json!(id_default))
            .expect("default");
        assert_eq!(d["capabilities"]["hostSessions"], serde_json::json!(true));
        assert_eq!(d["capabilities"]["canonicalMessage"], serde_json::json!(false));
        let a = keys
            .iter()
            .find(|k| k["id"] == serde_json::json!(id_all))
            .expect("all");
        assert_eq!(a["capabilities"]["sandboxes"], serde_json::json!(true));
        let s = keys
            .iter()
            .find(|k| k["id"] == serde_json::json!(id_struct))
            .expect("struct");
        assert_eq!(s["capabilities"]["sandboxes"], serde_json::json!(true));
        assert_eq!(s["capabilities"]["hostSessions"], serde_json::json!(false));
        assert!(
            !list.body.contains("cap-bad"),
            "rejected create must not mint a row"
        );
    }

    #[test]
    fn ping_echoes_principal_and_no_secret() {
        let resp = handle_v1_ping("owner");
        assert_eq!(resp.status, "200 OK");
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["ok"], serde_json::json!(true));
        assert_eq!(v["principal"], serde_json::json!("owner"));
        // F3: ping echoes the capability object (gate-state coverage lives in
        // api_enabled_combos_and_capability_shape + it_contract/api_gate_integration.rs).
        assert!(v["api"]["enabled"].is_boolean(), "body={}", resp.body);
        assert!(
            matches!(v["api"]["sandboxes"].as_str(), Some("microvm") | Some("none")),
            "body={}",
            resp.body
        );
    }
}

#[cfg(test)]
mod subdomain_attribution_route_tests {
    //! 0074 — `POST /cli/tunnel/subdomains/{claim,unclaim}` handler
    //! coverage against the shared in-memory test DB. Labels/paths are
    //! process-unique sentinels so parallel tests sharing that DB can't
    //! collide; each test cleans up its rows.
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn make_project(suffix: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4().to_string();
        let path = format!("/tmp/attrib-{suffix}-{}", std::process::id());
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR IGNORE INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, "attrib-test", path],
        )
        .expect("insert project");
        (id, path)
    }

    fn attribution_of(label: &str) -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::SubdomainWorkspace::map(&conn)
            .expect("map")
            .get(&label.trim().to_ascii_lowercase())
            .cloned()
    }

    fn cleanup(label: &str, project_id: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = k2_core::db::schema::SubdomainWorkspace::unclaim(&conn, label);
        let _ = conn.execute(
            "DELETE FROM projects WHERE id = ?1",
            rusqlite::params![project_id],
        );
    }

    /// Claim by workspace PATH (the CLI's `$PROJECT` context) resolves to
    /// the project ID, writes the row, and echoes both back; unclaim then
    /// removes it and reports `removed:true` / `false` honestly.
    #[test]
    fn claim_by_path_then_unclaim_roundtrip() {
        let (id, path) = make_project("roundtrip");
        let label = format!("rt-{}", std::process::id());

        let resp = handle_subdomain_claim(&params(&[("label", &label), ("project", &path)]));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["success"], serde_json::json!(true));
        assert_eq!(v["label"], serde_json::json!(label));
        assert_eq!(v["projectId"].as_str(), Some(id.as_str()));
        assert_eq!(attribution_of(&label).as_deref(), Some(id.as_str()));

        let resp = handle_subdomain_unclaim(&params(&[("label", &label), ("project", &path)]));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["removed"], serde_json::json!(true));
        assert_eq!(attribution_of(&label), None);

        // Second unclaim: still 200, but honestly removed:false.
        let resp = handle_subdomain_unclaim(&params(&[("label", &label), ("project", &path)]));
        assert_eq!(resp.status, "200 OK");
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["removed"], serde_json::json!(false));

        cleanup(&label, &id);
    }

    /// Claim also accepts the project ID directly (the renderer's
    /// context). A re-claim by ANOTHER workspace is refused (409, no
    /// rewrite) for members and agents, even with `transfer=1`; only an
    /// owner/admin transfer moves it. A foreign unclaim is refused too,
    /// and a workspace-less unclaim is owner/admin only.
    #[test]
    fn claim_by_id_and_foreign_reclaim_is_refused_until_owner_transfer() {
        let _home = crate::test_support::TempHome::new();
        let (id_a, _) = make_project("repoint-a");
        let (id_b, path_b) = make_project("repoint-b");
        let label = format!("rp-{}", std::process::id());

        let resp = handle_subdomain_claim(&params(&[("label", &label), ("project", &id_a)]));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(attribution_of(&label).as_deref(), Some(id_a.as_str()));

        let resp = handle_subdomain_claim(&params(&[("label", &label), ("project", &id_b)]));
        assert_eq!(resp.status, "409 Conflict", "body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(v["code"], "label_owned_by_other_workspace");
        // N6: the holder's agent and address, never its id or path.
        assert!(v["owner"]["agent"].is_string(), "{v}");
        assert!(v["owner"].get("path").is_none() && v["owner"].get("projectId").is_none(), "{v}");
        assert!(!resp.body.contains(&id_a), "no id leak: {v}");
        assert_eq!(attribution_of(&label).as_deref(), Some(id_a.as_str()));

        let resp = handle_subdomain_claim(&params(&[
            ("label", &label),
            ("project", &id_b),
            ("transfer", "1"),
        ]));
        assert_eq!(resp.status, "403 Forbidden", "member transfer; body={}", resp.body);
        assert_eq!(attribution_of(&label).as_deref(), Some(id_a.as_str()));

        let resp = handle_subdomain_unclaim(&params(&[("label", &label), ("project", &path_b)]));
        assert_eq!(resp.status, "409 Conflict", "foreign unclaim; body={}", resp.body);
        let resp = handle_subdomain_unclaim(&params(&[("label", &label)]));
        assert_eq!(resp.status, "403 Forbidden", "workspace-less unclaim; body={}", resp.body);
        assert_eq!(attribution_of(&label).as_deref(), Some(id_a.as_str()));

        let mgr = crate::label_owner::Caller::Manager { actor: "owner-token".into() };
        let resp = crate::label_owner::with_caller(mgr, || {
            handle_subdomain_claim(&params(&[
                ("label", &label),
                ("project", &path_b),
                ("transfer", "1"),
            ]))
        });
        assert_eq!(resp.status, "200 OK", "owner transfer; body={}", resp.body);
        assert_eq!(attribution_of(&label).as_deref(), Some(id_b.as_str()));
        let audited = k2_core::auth_audit::tail(50)
            .expect("audit tail")
            .into_iter()
            .any(|e| e["event"] == "label-transfer");
        assert!(audited, "owner transfer must write a label-transfer audit line");

        cleanup(&label, &id_a);
        cleanup(&label, &id_b);
    }

    /// Fail-loud inputs: a missing/blank label, a missing project, and an
    /// unregistered workspace are 400s — never a silent half-write.
    #[test]
    fn claim_rejects_bad_inputs() {
        let (id, path) = make_project("badinput");
        let label = format!("bad-{}", std::process::id());

        let resp = handle_subdomain_claim(&params(&[("project", &path)]));
        assert_eq!(resp.status, "400 Bad Request", "missing label must 400");
        let resp = handle_subdomain_claim(&params(&[("label", "  "), ("project", &path)]));
        assert_eq!(resp.status, "400 Bad Request", "blank label must 400");
        let resp = handle_subdomain_claim(&params(&[("label", &label)]));
        assert_eq!(resp.status, "400 Bad Request", "missing project must 400");
        let resp = handle_subdomain_claim(&params(&[
            ("label", &label),
            ("project", "/nowhere/not-registered"),
        ]));
        assert_eq!(resp.status, "400 Bad Request", "unknown workspace must 400");
        assert_eq!(attribution_of(&label), None, "no row on any rejected path");

        let resp = handle_subdomain_unclaim(&params(&[]));
        assert_eq!(resp.status, "400 Bad Request", "unclaim without label must 400");

        cleanup(&label, &id);
    }

    /// The GET chain 405s the POST-only claim/unclaim/refresh paths
    /// (feedback_post_only_route_guards) while the sibling read route
    /// stays a 200 GET.
    #[test]
    fn get_chain_405s_claim_unclaim_and_refresh() {
        let p = HashMap::new();
        for path in [
            "/cli/tunnel/subdomains/claim",
            "/cli/tunnel/subdomains/unclaim",
            "/cli/tunnel/subdomains/refresh",
        ] {
            let resp = dispatch(path, &p).expect("route must be known to the GET chain");
            assert_eq!(resp.status, "405 Method Not Allowed", "path={path}");
        }
        let resp = dispatch("/cli/tunnel/subdomains", &p).expect("read route");
        assert_eq!(resp.status, "200 OK");
    }

    /// Refresh with no tunnel configured (blank subdomain/token under a
    /// sandboxed `$HOME`) is an explicit 400 — never a silent no-op and
    /// never a control-plane call. Covers both the missing-file default
    /// config and a saved-but-blank config.
    #[test]
    fn refresh_without_tunnel_config_is_400() {
        crate::test_support::with_temp_home(|| {
            let resp = handle_subdomain_refresh();
            assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
            assert_eq!(v["error"], serde_json::json!("this server has no handle yet: choose one in Settings → Network → Server handle"));

            // A config with a subdomain but NO token is still unconfigured.
            let cfg = k2_core::tunnel::TunnelConfig {
                subdomain: "rosita".to_string(),
                ..Default::default()
            };
            k2_core::tunnel::config::save(&cfg).expect("save sandboxed config");
            let resp = handle_subdomain_refresh();
            assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
            assert_eq!(v["error"], serde_json::json!("this server has no handle yet: choose one in Settings → Network → Server handle"));
        });
    }

    /// Successful claim and unclaim both fire the best-effort map-refresh
    /// nudge (the cfg(test) seam counts instead of touching the network);
    /// a rejected claim (bad input) fires nothing.
    #[test]
    fn claim_and_unclaim_nudge_a_map_refresh() {
        let (id, path) = make_project("nudge");
        let label = format!("ndg-{}", std::process::id());

        let before = test_refresh_nudges::count();
        let resp = handle_subdomain_claim(&params(&[("label", &label), ("project", &path)]));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let after_claim = test_refresh_nudges::count();
        assert!(after_claim > before, "claim must nudge a refresh");

        let resp = handle_subdomain_unclaim(&params(&[("label", &label), ("project", &path)]));
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            test_refresh_nudges::count() > after_claim,
            "unclaim must nudge a refresh"
        );

        // (No exact-equality "rejected input doesn't nudge" assert here:
        // the counter is process-global and other tests bump it in
        // parallel. The nudge sits strictly AFTER every early 400 return
        // in the handlers — see `claim_rejects_bad_inputs` for the 400s.)
        cleanup(&label, &id);
    }
}

#[cfg(test)]
mod connections_list_users_tests {
    use super::*;
    use k2_core::connect_users::{self, Role};

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn make_project(suffix: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4().to_string();
        let path = format!("/tmp/conn-users-{suffix}-{}", uuid::Uuid::new_v4());
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, suffix, path],
        )
        .expect("insert project");
        (id, path)
    }

    fn assert_users_redacted(users: &serde_json::Value) {
        let arr = users.as_array().expect("users must be an array");
        assert!(!arr.is_empty(), "users[] must include at least the host owner");
        for u in arr {
            let obj = u.as_object().expect("user row object");
            let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                vec!["disabled", "displayName", "firstName", "lastName", "role", "username"],
                "users[] rows must be username/role/disabled + names only: {u}"
            );
            let dumped = u.to_string();
            assert!(
                !dumped.contains("password")
                    && !dumped.contains("hash")
                    && !dumped.contains("created")
                    && !dumped.contains("token_epoch")
                    && !dumped.contains("tokenEpoch"),
                "users[] leaked a secret: {dumped}"
            );
        }
    }

    #[test]
    fn default_list_json_has_no_users_key() {
        crate::test_support::with_temp_home(|| {
            let (_id, path) = make_project("default");
            let resp = dispatch(
                "/cli/connections",
                &params(&[("project", &path), ("action", "list")]),
            )
            .expect("connections list");
            assert_eq!(resp.status, "200 OK", "body={}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
            assert!(v.get("connections").is_some(), "list envelope: {}", resp.body);
            assert!(
                v.get("users").is_none(),
                "default list must not include users: {}",
                resp.body
            );
        });
    }

    #[test]
    fn users_query_adds_redacted_people_including_members_and_disabled() {
        crate::test_support::with_temp_home(|| {
            let (_id, path) = make_project("with-users");
            connect_users::add_user("julie", "password1").expect("add");
            connect_users::set_role("julie", Role::Admin).expect("role");
            connect_users::add_user("member1", "password1").expect("add");
            connect_users::add_user("viewy", "password1").expect("add");
            connect_users::add_user("ghost", "password1").expect("add");
            connect_users::set_disabled("ghost", true).expect("disable");

            let resp = dispatch(
                "/cli/connections",
                &params(&[("project", &path), ("action", "list"), ("users", "1")]),
            )
            .expect("connections list+users");
            assert_eq!(resp.status, "200 OK", "body={}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
            assert!(v.get("connections").is_some());
            let users = v.get("users").expect("users key");
            assert_users_redacted(users);
            let names: Vec<&str> = users
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|u| u.get("username").and_then(|n| n.as_str()))
                .collect();
            assert!(
                names.iter().any(|n| *n == "owner" || *n == "Owner"),
                "empty-settings owner row must be present; got {names:?}"
            );
            assert!(names.contains(&"member1"), "member must appear: {names:?}");
            assert!(names.contains(&"viewy"), "second member must appear: {names:?}");
            assert!(names.contains(&"ghost"), "disabled must appear: {names:?}");
            let ghost = users
                .as_array()
                .unwrap()
                .iter()
                .find(|u| u["username"] == "ghost")
                .unwrap();
            assert_eq!(ghost["disabled"], serde_json::json!(true));
            assert_eq!(
                users
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|u| u["username"] == "viewy")
                    .unwrap()["role"],
                serde_json::json!("member")
            );
            assert_eq!(
                users
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|u| u["username"] == "member1")
                    .unwrap()["role"],
                serde_json::json!("member")
            );

            let via_alias = dispatch(
                "/cli/connections",
                &params(&[
                    ("project", &path),
                    ("action", "list"),
                    ("include_users", "1"),
                ]),
            )
            .expect("include_users alias");
            assert_eq!(via_alias.status, "200 OK", "body={}", via_alias.body);
            let v2: serde_json::Value = serde_json::from_str(&via_alias.body).expect("json");
            assert!(v2.get("users").is_some());
        });
    }

    /// 0.46.0: people rows carry the real names (display only); a
    /// nameless row shows its username as displayName.
    #[test]
    fn users_rows_carry_real_names() {
        crate::test_support::with_temp_home(|| {
            let (_id, path) = make_project("with-names");
            connect_users::add_user("julie", "password1").expect("add");
            connect_users::add_user("member1", "password1").expect("add");
            connect_users::add_user("zoe", "password1").expect("add");
            connect_users::set_names("julie", Some("Julie"), Some("Park")).expect("names");
            connect_users::set_names("zoe", Some("Rosita"), Some("Long")).expect("names");
            k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["zoe"] })).expect("link");
            let resp = dispatch(
                "/cli/connections",
                &params(&[("project", &path), ("action", "list"), ("users", "1")]),
            )
            .expect("connections list+users");
            assert_eq!(resp.status, "200 OK", "body={}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
            let users = v["users"].as_array().expect("users").clone();
            let row = |n: &str| {
                users
                    .iter()
                    .find(|u| u["username"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(n)))
                    .unwrap_or_else(|| panic!("no row {n}: {users:?}"))
                    .clone()
            };
            let julie = row("julie");
            assert_eq!(julie["firstName"], "Julie");
            assert_eq!(julie["lastName"], "Park");
            assert_eq!(julie["displayName"], "Julie Park");
            let m = row("member1");
            assert_eq!(m["firstName"], serde_json::Value::Null);
            assert_eq!(m["displayName"], "member1");
            // The owner is its linked account's row (identity = username).
            assert!(users.iter().all(|u| u["username"] != "owner"), "no separate owner row: {users:?}");
            let z = row("zoe");
            assert_eq!(z["displayName"], "Rosita Long");
        });
    }
}

/// `k2 heartbeat show <name> --workspace <ws>` (0.46.6): the named
/// workspace is read, not the caller's; a passport naming another
/// workspace is refused, never answered with its own heartbeat.
#[cfg(test)]
mod heartbeat_workspace_param_tests {
    use super::dispatch;
    use std::collections::HashMap;

    fn workspace_with_heartbeat(home: &std::path::Path, tag: &str, body: &str) -> (String, String, String) {
        let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let dir = home.join(&handle);
        let rel = ".k2/heartbeats/nightly/WAKEUP.md";
        std::fs::create_dir_all(dir.join(".k2/heartbeats/nightly")).unwrap();
        std::fs::write(dir.join(rel), body).unwrap();
        let path = dir.to_string_lossy().to_string();
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![id, handle, path],
        )
        .unwrap();
        k2_core::db::schema::AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &id, "nightly", "hourly", "{}", rel, true)
            .unwrap();
        (id, path, handle)
    }

    fn show(params: &[(&str, &str)]) -> (String, serde_json::Value) {
        let p: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let r = dispatch("/cli/heartbeat/show", &p).expect("heartbeat show is handled");
        (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
    }

    #[test]
    fn workspace_names_the_heartbeat_to_read() {
        let home = crate::test_support::TempHome::new();
        k2_core::db::init_for_tests();
        let (_mine, my_path, _) = workspace_with_heartbeat(home.path(), "hbme", "MINE\n");
        let (_theirs, their_path, their_handle) = workspace_with_heartbeat(home.path(), "hbthem", "THEIRS\n");

        // No --workspace: the caller's own (project=), as before.
        let (s, v) = show(&[("project", &my_path), ("name", "nightly")]);
        assert_eq!(s, "200 OK", "{v}");
        assert!(v["instructions"].as_str().unwrap_or("").contains("MINE"), "{v}");

        // --workspace by handle or path reads THAT workspace (the owner).
        for ws in [their_handle.as_str(), their_path.as_str()] {
            let (s, v) = show(&[("project", &my_path), ("name", "nightly"), ("workspace", ws)]);
            assert_eq!(s, "200 OK", "{ws}: {v}");
            assert!(v["instructions"].as_str().unwrap_or("").contains("THEIRS"), "{ws}: {v}");
        }

        // An unknown workspace is an error, never the caller's heartbeat.
        let (s, v) = show(&[("project", &my_path), ("name", "nightly"), ("workspace", "no-such-ws-xyz")]);
        assert_eq!(s, "400 Bad Request", "{v}");
        assert!(v["error"].as_str().unwrap_or("").contains("workspace not found"), "{v}");
    }

    #[test]
    fn a_passport_may_name_only_its_own_workspace() {
        let home = crate::test_support::TempHome::new();
        k2_core::db::init_for_tests();
        let (mine, my_path, my_handle) = workspace_with_heartbeat(home.path(), "hbpme", "MINE\n");
        let (_t, _their_path, their_handle) = workspace_with_heartbeat(home.path(), "hbpthem", "THEIRS\n");
        // What stamp_principal leaves for a passport: project = its own path.
        let stamped = [
            ("project", my_path.as_str()),
            ("project_id", mine.as_str()),
            (crate::caller_workspace::PRINCIPAL_BOUND_KEY, "1"),
            ("name", "nightly"),
        ];
        let mut other = stamped.to_vec();
        other.push(("workspace", their_handle.as_str()));
        let (s, v) = show(&other);
        assert_eq!(s, "403 Forbidden", "{v}");
        assert_eq!(v["error"]["code"], "other_workspace", "{v}");

        let mut own = stamped.to_vec();
        own.push(("workspace", my_handle.as_str()));
        let (s, v) = show(&own);
        assert_eq!(s, "200 OK", "{v}");
        assert!(v["instructions"].as_str().unwrap_or("").contains("MINE"), "{v}");
    }
}

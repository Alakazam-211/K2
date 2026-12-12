//! Smart heartbeat launch — single entry point for the Launch button,
//! the `k2 heartbeat launch <name>` CLI verb, and the cron-tick
//! scheduler. Per the daemon-first principle, all the decision +
//! spawn logic lives here in the daemon; the Tauri command and CLI
//! sub-command are thin proxies that hit the `/cli/heartbeat/launch`
//! HTTP route which calls [`smart_launch`].
//!
//! Decision tree (matches the spec in the heartbeats PRD):
//!
//! 1. `agent_heartbeats.last_session_id` is None
//!    → Fresh fire. Spawns an interactive PTY and delivers the wake
//!      prompt into it through the guarded `k2 msg` path.
//!
//! Wake prompt (0.45.6): bodies over
//! `wake_prompts::WAKE_PROMPT_INLINE_MAX_BYTES` go as a one-line pointer
//! to WAKEUP.md, never pasted where a TUI could keep only the tail.
//! Every PTY branch records `fired` only after the prompt was written
//! into a live agent; otherwise the fire is a recorded failure (GH #61).
//!
//! 2. `last_session_id` is Some + a live PTY in `session_lookup`
//!    has `--resume <session_id>` in its args
//!    → Inject. Writes the WAKEUP.md body + `\r` to the live PTY's
//!      input — same content the fresh path would send via
//!      `--append-system-prompt`, just delivered as a turn message
//!      into the running session.
//!
//! 3. `last_session_id` is Some + no live PTY
//!    → Resume + new PTY with both `--resume <session_id>` AND
//!      `--append-system-prompt <wakeup>` so Claude resumes the
//!      saved session and immediately receives the wakeup
//!      directive.
//!
//! In all three cases a `heartbeat_fires` audit row is written so
//! `k2 heartbeat status <name>` reflects the decision.
//!
//! 0.46.9 (field report 2026-11-05): before a fire injects into, reuses or
//! resumes a heartbeat session, `hb_stale` checks it. A session whose last
//! turn was a limit or sign-in error, or that runs on a token a new start
//! would no longer pick, is replaced (killed, then a fresh spawn that runs
//! the login pick). The fire record says what happened: `delivered`,
//! `delivered into live session`, `restarted: token changed`,
//! `restarted: weekly limit`, `restarted: usage limit`, `restarted: signed
//! out`. `k2 heartbeat restart <name>` ([`restart_session`]) lets an agent
//! restart its own heartbeat's session.

use std::path::Path;

use k2_core::workspace::agent_identity::{resolve_agent_name, resolve_project_id};
use k2_core::workspace::wake_prompts as wake;
use k2_core::db::schema::{AgentHeartbeat, HeartbeatFire, LeaseCheck, LeaseOutcome};
use k2_core::session::SessionId;

use crate::session_lookup;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;

/// Decision returned by the planner half of smart-launch. Useful for
/// callers (and tests) that want to assert what would happen without
/// performing the spawn / write side effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchDecision {
    FreshFire,
    Inject {
        /// k2so session id of the live PTY we'll write into.
        target_session_id: String,
    },
    ResumeAndFire {
        claude_session_id: String,
    },
}

/// Run the full smart-launch flow. Returns a JSON value matching the
/// shape `triage::handle_heartbeat_fire` returns so existing CLI/UI
/// callers parse it without changes.
///
/// Entry point for manual launches (Launch button, `k2 heartbeat
/// launch`) — always an on-time fire. The scheduler tick calls
/// [`smart_launch_with_origin`] so catch-up fires carry their
/// originally-scheduled time into the audit trail.
pub fn smart_launch(project_path: &str, name: &str) -> serde_json::Value {
    smart_launch_with_origin(project_path, name, None)
}

/// [`smart_launch`] with fire provenance. `catchup_of` is the RFC3339
/// originally-scheduled time when this fire recovers a missed
/// occurrence (evaluator returned `DueCatchUp`); success then audits
/// `fired_catchup` instead of `fired` so the trail distinguishes
/// on-time fires from recovered misses (owner decision 1 of the
/// reliability overhaul).
pub fn smart_launch_with_origin(
    project_path: &str,
    name: &str,
    catchup_of: Option<&str>,
) -> serde_json::Value {
    smart_launch_checked(project_path, name, catchup_of, LeaseCheck::Manual)
}

/// Scheduler-origin launch (HB14). `evaluated_last_fired` is the
/// `last_fired` the due evaluator read; the lease is taken only if it is
/// unchanged, so two tickers that judged the same slot due fire it once
/// (HB3). A lost race returns `decision: "skipped_already_fired"` and
/// writes no audit row — it is a non-event, like a not-yet-due tick.
pub fn smart_launch_scheduled(
    project_path: &str,
    name: &str,
    catchup_of: Option<&str>,
    evaluated_last_fired: Option<&str>,
) -> serde_json::Value {
    smart_launch_checked(
        project_path,
        name,
        catchup_of,
        LeaseCheck::Scheduled(evaluated_last_fired),
    )
}

/// AH16/AH27 — an app's fire now. Same manual launch, but the lease claim
/// refuses while ANY fire holds the lease (every `concurrency_policy`),
/// checked inside the lease transaction. A refusal answers
/// `decision: "skipped_locked"`.
pub fn smart_launch_app(project_path: &str, name: &str) -> serde_json::Value {
    smart_launch_checked(project_path, name, None, LeaseCheck::App)
}

thread_local! {
    /// AH18 — the actor stamped on every audit row a MANUAL (or app) fire
    /// writes on this thread. Scheduler-origin fires leave it `None`, so
    /// their rows keep `actor` NULL even when a request thread runs them.
    static FIRE_ACTOR: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

fn fire_actor() -> Option<String> {
    FIRE_ACTOR.with(|c| c.borrow().clone())
}

/// Sets [`FIRE_ACTOR`] for one launch and restores the previous value.
struct FireActorGuard(Option<String>);
impl FireActorGuard {
    fn set(actor: Option<String>) -> Self {
        Self(FIRE_ACTOR.with(|c| std::mem::replace(&mut *c.borrow_mut(), actor)))
    }
}
impl Drop for FireActorGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        FIRE_ACTOR.with(|c| *c.borrow_mut() = prev);
    }
}

/// The lane and the after-fire step around one launch. A reminder fires on
/// its agent's one-at-a-time lane (`agent_wake`); a heartbeat keeps its own
/// lease and concurrency policy, unchanged.
fn smart_launch_checked(
    project_path: &str,
    name: &str,
    catchup_of: Option<&str>,
    check: LeaseCheck<'_>,
) -> serde_json::Value {
    let special = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        resolve_project_id(&conn, project_path).and_then(|pid| {
            match AgentHeartbeat::get_by_name(&conn, &pid, name) {
                Ok(Some(h)) if h.kind != k2_core::db::schema::HEARTBEAT_KIND => Some((pid, h)),
                _ => None,
            }
        })
    };
    let Some((project_id, hb)) = special else {
        return smart_launch_inner(project_path, name, catchup_of, check);
    };
    if hb.is_mail_digest() {
        return launch_mail_digest(project_path, &project_id, &hb, catchup_of, check);
    }
    let out = crate::agent_wake::with_agent(&project_id, || {
        smart_launch_inner(project_path, name, catchup_of, check)
    });
    if out["success"].as_bool() == Some(true) && k2_core::heartbeats::reminders::set_by_a_person(&hb.created_by) {
        // A person set it, so a person hears it went off. An agent's own
        // reminder stays in its session (Chatter records the line).
        let short: String = hb.body.as_deref().unwrap_or_default().chars().take(200).collect();
        k2_core::heartbeats::reminders::post_note(project_path, k2_core::heartbeats::reminders::NOTE_FIRED, &format!("Reminder fired: {short}"));
    }
    out
}

/// A mail digest fire: nothing new means no wake (one `skipped_empty` audit
/// row, and the schedule counts on from now); otherwise the prepared digest
/// goes out on the normal paths, and its notices are marked once delivered.
fn launch_mail_digest(
    project_path: &str,
    project_id: &str,
    hb: &AgentHeartbeat,
    catchup_of: Option<&str>,
    check: LeaseCheck<'_>,
) -> serde_json::Value {
    use crate::mail::watch::digest;
    let agent_name = resolve_agent_name(project_path).unwrap_or_default();
    let wakeup_abs = Path::new(project_path).join(&hb.wakeup_path);
    let Some(prepared) = digest::prepare(project_id, hb, &wakeup_abs, &digest::real_subjects) else {
        digest::record_empty(project_id, hb, &agent_name);
        return serde_json::json!({
            "success": false,
            "decision": digest::DECISION_SKIPPED_EMPTY,
            "reason": "no new mail",
            "name": hb.name,
        });
    };
    let ids = prepared.ids.clone();
    digest::set_prepared(prepared);
    let out = crate::agent_wake::with_agent(project_id, || {
        smart_launch_inner(project_path, &hb.name, catchup_of, check)
    });
    let _ = digest::take_prepared();
    if out["success"].as_bool() == Some(true) {
        digest::mark_digested(&ids, chrono::Utc::now().timestamp());
    }
    out
}

thread_local! {
    /// prd-heartbeat-when-v1 §4.4: what a wake-when heartbeat's check found,
    /// handed to [`row_delivery`] on the launching thread (as the mail
    /// digest hands its prompt over).
    static WHEN_FOUND: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// A wake-when heartbeat's wake: its WAKEUP.md, then `found` (the check's
/// block), on the agent's one-at-a-time lane. The normal fire paths do the
/// rest (target, policy, the `fired` row with `mode = 'when'`, which the
/// wake budget counts).
pub fn launch_when(project_path: &str, project_id: &str, name: &str, found: &str) -> serde_json::Value {
    WHEN_FOUND.with(|c| *c.borrow_mut() = Some(found.to_string()));
    let out = crate::agent_wake::with_agent(project_id, || smart_launch_inner(project_path, name, None, LeaseCheck::Manual));
    WHEN_FOUND.with(|c| c.borrow_mut().take());
    out
}

/// The wake-when delivery: the WAKEUP.md body, then the found block. The
/// whole thing is pasted while it fits the inline limit; past it the body
/// goes as the usual pointer to the file, and the found block (at most
/// 3 KiB) still follows it, so a pointer never hides what was found.
fn when_delivery(wakeup_abs: &Path, name: &str, found: &str) -> Option<wake::WakeDelivery> {
    let body = wake::compose_wake_prompt_from_path(wakeup_abs)?;
    let body_bytes = body.len();
    if body_bytes + 7 + found.len() <= wake::WAKE_PROMPT_INLINE_MAX_BYTES {
        return Some(wake::WakeDelivery { prompt: format!("{body}\n\n---\n\n{found}"), mode: wake::WakePromptMode::Inline, body_bytes });
    }
    let pointer = wake::wake_pointer_prompt(wakeup_abs, name, body_bytes);
    Some(wake::WakeDelivery { prompt: format!("{pointer}\n\n---\n\n{found}"), mode: wake::WakePromptMode::Pointer, body_bytes })
}

fn smart_launch_inner(
    project_path: &str,
    name: &str,
    catchup_of: Option<&str>,
    check: LeaseCheck<'_>,
) -> serde_json::Value {
    let actor = match check {
        LeaseCheck::Manual | LeaseCheck::App => crate::heartbeat_routes::request_actor(),
        LeaseCheck::Scheduled(_) => None,
    };
    let _actor_guard = FireActorGuard::set(actor);
    // Heartbeat S3 (HB19/HB23): on every return below, re-derive the
    // stored next_fire_at / wait_reason and emit heartbeat_roster_changed.
    let _s3_outcome = crate::heartbeat_wait::FireOutcomeGuard::new(project_path, name);
    if name.is_empty() {
        return error_value("error", "missing 'name' parameter", name);
    }

    // Look up the heartbeat row + agent.
    let (hb, agent_name, project_id) = match resolve_row(project_path, name) {
        Ok(t) => t,
        Err(decision) => return decision,
    };

    // Validate WAKEUP.md is present so we can deliver content in any
    // of the three branches below.
    let wakeup_abs = Path::new(project_path).join(&hb.wakeup_path);
    // W6: a reminder's text is in the row; it has no WAKEUP.md to lose. A
    // mail digest's WAKEUP.md is optional.
    if hb.kind == k2_core::db::schema::HEARTBEAT_KIND && !wakeup_abs.exists() {
        write_audit(&project_id, &agent_name, &hb, "wakeup_file_missing",
            &format!("manual launch failed: {} not found", hb.wakeup_path));
        return error_value("wakeup_file_missing",
            &format!("WAKEUP.md missing at {}", hb.wakeup_path), name);
    }

    // Folder-trust gate (prd-security-sweep-0464-v1 SS11): while the
    // workspace's folder waits for a person to trust it (or after "Don't
    // trust"), heartbeat fires are skipped, not failed: no spawn, no inject
    // into a running session, and no strike toward auto-disable. The card
    // is presented (once) by the check itself.
    if let Some(r) = crate::folder_trust::heartbeat_hold(project_path, &project_id) {
        write_audit(&project_id, &agent_name, &hb, "held_folder_trust",
            &format!("held: folder trust ({})", r.error));
        return serde_json::json!({
            "success": false,
            "decision": "held_folder_trust",
            "reason": "held: folder trust",
            "error": r.error,
            "decide": r.decide,
            "name": hb.name,
        });
    }

    // Atomic claim of the in-flight lease — fixes the pre-existing
    // TOCTOU between scheduler eval and spawn. Honors the row's
    // `concurrency_policy`: under `forbid` (default) a second caller
    // sees `in_flight_started_at IS NOT NULL` and gets `false`.
    // Boot-time `sweep_stale_leases` clears leases left behind by
    // a daemon that crashed mid-spawn.
    match acquire_lease(&project_id, &hb.name, check) {
        LeaseOutcome::Acquired => {}
        LeaseOutcome::AlreadyFired => {
            return serde_json::json!({
                "success": false,
                "decision": "skipped_already_fired",
                "reason": "another tick already fired this slot",
                "name": hb.name,
            });
        }
        LeaseOutcome::InFlight | LeaseOutcome::Missing => {
            write_audit(&project_id, &agent_name, &hb, "skipped_locked",
                "smart_launch: heartbeat already in flight");
            return serde_json::json!({
                "success": false,
                "decision": "skipped_locked",
                "reason": "heartbeat already in flight",
                "name": hb.name,
            });
        }
    }

    // 0.37.8 — opt-in: deliver into the workspace's pinned chat
    // session via `workspace_msg::deliver_live`, the same smart
    // cascade `k2 msg --wake` uses. Reuses the four-branch primitive
    // (active_terminal_id alive → inject / argv-scan / saved
    // session_id → resume_and_fire / nothing → fresh_fire) keyed on
    // `workspace_sessions` columns so heartbeat-driven activity lands
    // in the same JSONL the workspace's chat tab is reading from.
    //
    // The heartbeat's own `last_session_id` and `active_terminal_id`
    // stay untouched on this path — un-checking the flag restores the
    // legacy behavior with the historical session intact.
    if hb.use_workspace_session {
        return run_workspace_session_delivery(
            project_path,
            &project_id,
            &agent_name,
            &hb,
            &wakeup_abs,
            catchup_of,
        );
    }

    let saved_session = hb.last_session_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // ── Resolve live-PTY candidates (keeping the handles) ──────────────
    //
    // 0.39.x dismiss-reap safety: a candidate PTY is only eligible for
    // Branch 2 (inject) if its child is actually alive. The dismiss-reap
    // path (15s after a workspace leaves the Active bar) calls v2/close →
    // unregister, which clears this row's active_terminal_id and kills
    // the child — so the lookups below normally miss. But a stale pointer
    // (daemon restart mid-teardown, a zombie child whose ChildExit landed
    // before unregister) could still resolve a registered-but-dead
    // session. `find_live_for_resume` (Branch 2b) already filters dead
    // children; here we resolve the stamped-pointer candidate (Branch 2a)
    // and probe its liveness so the pure planner can reject a corpse and
    // fall through to Branch 3 (resume + fresh PTY) instead of injecting
    // a WAKEUP into a dead PTY.

    // Branch 2a candidate: the SQL-stamped active_terminal_id. This is the
    // source of truth for which PTY this heartbeat is bonded to — honored
    // first so every fire lands in the same PTY a previous fire chose,
    // even when multiple live PTYs share the same `--resume <id>` argv.
    let mut active_candidate: Option<session_lookup::LiveSession> = None;
    let mut stale_active_stamp = false;
    if let Some(active_id_str) = hb.active_terminal_id.as_deref()
        .filter(|s| !s.is_empty())
    {
        match SessionId::parse(active_id_str)
            .and_then(|sid| session_lookup::lookup_by_session_id(&sid))
        {
            Some(live) if live.is_child_alive() => active_candidate = Some(live),
            // Stamp pointed at a corpse, a dead/zombie child, or an
            // unparseable id — mark it for cleanup so we don't keep
            // stumbling on the same dead pointer next fire.
            _ => stale_active_stamp = true,
        }
    }

    // Branch 2b candidate: argv-scan fallback for the cold-start case
    // (first fire after restart, or active_terminal_id was just cleared).
    // Only alive children are returned (filtered inside the helper).
    let argv_candidate = saved_session
        .as_deref()
        .and_then(find_live_for_resume);

    // On-disk existence for the self-heal branch — a saved session
    // whose on-disk conversation was never written (daemon restart in
    // the spawn → wakeup-write window) would make a `--resume <ghost>`
    // fail; the planner routes that to a fresh fire instead.
    //
    // Slice 3b: the probe goes through the RESOLVED default agent's
    // ProviderResume adapter (was a hardcoded
    // `claude_session_file_exists`). A claude default keeps the
    // byte-identical probe; a non-claude default probes its own store
    // (so a grok-preminted `last_session_id` verifies against grok's
    // sessions dir); an unknown provider can never verify → treated as
    // missing, so the planner self-heals to a fresh fire (clearing the
    // ghost id) instead of attempting a wrong-grammar resume. The same
    // gate also self-heals a CROSS-provider stale id (default agent
    // changed after the id was stamped): the new provider's store
    // doesn't contain it → fresh fire.
    let resolved_default = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_resolve::resolve_agent_command(&conn, project_path)
    };
    // 0073 — session-provider override: a heartbeat whose delivery
    // session was pinned to a SPECIFIC provider's saved session
    // (`workspace_heartbeats.session_provider`, set via
    // /cli/heartbeat/set-session mode=session) probes and resumes
    // with THAT provider's adapter instead of the workspace default
    // agent's. NULL/empty = the pre-0073 behavior, byte-identical.
    let session_provider = hb
        .session_provider
        .as_deref()
        .filter(|s| !s.is_empty());
    let resolved_for_resume =
        resolve_session_provider_command(session_provider, &resolved_default);
    let saved_jsonl_exists = saved_session
        .as_deref()
        .map(|s| {
            let adapter = match session_provider {
                // Provider pinned with the session id → its own store.
                // Unknown provider (can't happen via set-session's
                // validation, but rows are data) → None → treated as
                // missing, so the planner self-heals to a fresh fire.
                Some(p) => {
                    k2_core::workspace::provider_resume::provider_resume_for_provider(p)
                }
                None => k2_core::workspace::provider_resume::provider_resume_for_command(
                    &resolved_default.command,
                ),
            };
            adapter
                .map(|a| a.session_file_exists(s, project_path))
                .unwrap_or(false)
        })
        .unwrap_or(false);

    // ── Pure branch selection ──────────────────────────────────────────
    let inputs = LaunchInputs {
        saved_session_id: saved_session.clone(),
        active_terminal_candidate: active_candidate.as_ref().map(|live| LiveCandidate {
            session_id: live.session_id().to_string(),
            child_alive: true, // already gated above
        }),
        argv_scan_candidate: argv_candidate.as_ref().map(|(_, live)| LiveCandidate {
            session_id: live.session_id().to_string(),
            child_alive: true, // find_live_for_resume only returns alive
        }),
        saved_jsonl_exists,
    };
    let decision = plan_launch_decision(&inputs);

    // Clear a stale active_terminal_id stamp once the decision is made
    // (regardless of branch) so the next fire starts from clean state.
    if stale_active_stamp {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = AgentHeartbeat::clear_active_terminal_id(&conn, &project_id, &hb.name);
    }

    let hb_key = hb_session_key(&project_id, &hb.name);

    // ── Dispatch on the decision, reusing the held live handles ─────────
    match decision {
        LaunchDecision::FreshFire => {
            // Distinguish the two fresh-fire causes for the audit trail:
            // (a) no saved session at all, vs (b) a saved session whose
            // JSONL vanished — the latter clears the ghost id first.
            let cause = if saved_session.is_some() && !saved_jsonl_exists {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let _ = AgentHeartbeat::clear_session_id(&conn, &project_id, &hb.name);
                FreshCause::GhostCleared
            } else {
                FreshCause::NoSavedSession
            };
            run_fresh_fire(project_path, &project_id, &agent_name, &hb, &wakeup_abs, catchup_of, cause)
        }
        LaunchDecision::Inject { .. } => {
            // 0.46.9: a stale live session (limit, sign-in error, token
            // changed) is replaced, never woken. A person's own chat tab
            // found by argv is left running; the heartbeat gets its own
            // new session.
            let target = active_candidate
                .as_ref()
                .map(|l| std::sync::Arc::clone(&l.0))
                .or_else(|| argv_candidate.as_ref().map(|(_, l)| std::sync::Arc::clone(&l.0)));
            if let Some(live) = target {
                let stale =
                    crate::hb_stale::check_live(&project_id, &hb_key, &live, saved_session.as_deref());
                match stale_step(&hb.name, chosen_session(&hb), stale) {
                    StaleStep::Proceed => {}
                    StaleStep::Replace(stale) => {
                        return run_fresh_fire(project_path, &project_id, &agent_name, &hb,
                            &wakeup_abs, catchup_of, FreshCause::Stale(stale));
                    }
                    StaleStep::Fail(msg) => {
                        return record_fire_failure(&project_id, &agent_name, &hb, &msg);
                    }
                }
            }
            // Prefer the stamped (2a) handle; fall back to the argv (2b)
            // handle. The planner already guaranteed one is present + alive.
            let session_id = saved_session.clone().unwrap_or_default();
            if let Some(live) = active_candidate {
                run_inject(project_path, &project_id, &agent_name, &hb,
                    &wakeup_abs, &session_id, String::new(), live, catchup_of)
            } else if let Some((live_agent, live)) = argv_candidate {
                run_inject(project_path, &project_id, &agent_name, &hb,
                    &wakeup_abs, &session_id, live_agent, live, catchup_of)
            } else {
                // Unreachable: planner returned Inject only when a
                // candidate existed. Defensive fall-through to resume.
                run_resume_and_fire(project_path, &project_id, &agent_name, &hb,
                    &wakeup_abs, &session_id, &resolved_for_resume, catchup_of)
            }
        }
        LaunchDecision::ResumeAndFire { claude_session_id } => {
            // 0.46.9: a saved conversation whose last turn was a limit or
            // sign-in error, or that was recorded on a token a new start
            // would not pick, is not resumed: a new session takes the wake.
            let stale = crate::hb_stale::check_saved(
                &project_id,
                &hb_key,
                &resolved_for_resume.command,
                &claude_session_id,
            );
            match stale_step(&hb.name, chosen_session(&hb), stale) {
                StaleStep::Proceed => {}
                StaleStep::Replace(stale) => {
                    return run_fresh_fire(project_path, &project_id, &agent_name, &hb,
                        &wakeup_abs, catchup_of, FreshCause::Stale(stale));
                }
                StaleStep::Fail(msg) => {
                    return record_fire_failure(&project_id, &agent_name, &hb, &msg);
                }
            }
            run_resume_and_fire(project_path, &project_id, &agent_name, &hb,
                &wakeup_abs, &claude_session_id, &resolved_for_resume, catchup_of)
        }
    }
}

/// The v2 map key of a heartbeat's own session.
pub fn hb_session_key(project_id: &str, name: &str) -> String {
    format!("{project_id}:hb:{name}")
}

/// What a fire does with a stale verdict ([`stale_step`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaleStep {
    /// Healthy, or a token change on a chosen session: wake it as before.
    Proceed,
    /// Kill it and start a new session (the heartbeat's own lane).
    Replace(crate::hb_stale::Stale),
    /// A chosen session (`k2 heartbeat session <n> --set`) that is stuck:
    /// K2 never retargets a person's choice, so the fire fails loudly.
    Fail(String),
}

/// 0.46.9: the heartbeat's own session is replaced when stale. A
/// heartbeat pinned to a chosen session (`session_provider` set) is never
/// silently moved off it: a limit or sign-in error fails the fire with a
/// message saying what to do; a token change alone wakes it as before (a
/// resume keeps its conversation's token by design).
pub fn stale_step(hb_name: &str, chosen: bool, stale: Option<crate::hb_stale::Stale>) -> StaleStep {
    let Some(s) = stale else { return StaleStep::Proceed };
    if !chosen {
        return StaleStep::Replace(s);
    }
    if s.reason == crate::hb_stale::StaleReason::TokenChanged {
        return StaleStep::Proceed;
    }
    StaleStep::Fail(format!(
        "stuck: {} ({}); this heartbeat delivers into a chosen session \
         ({CLI_NAME} heartbeat session {}), so {PRODUCT_NAME} does not replace it: fix that session, \
         or set --auto to let {PRODUCT_NAME} start a new one",
        s.reason.code().replace('_', " "),
        s.detail,
        hb_name
    ))
}

/// A heartbeat set to a chosen session (`k2 heartbeat session <n> --set`).
fn chosen_session(hb: &AgentHeartbeat) -> bool {
    hb.session_provider.as_deref().is_some_and(|p| !p.trim().is_empty())
}

/// Why a fire starts (or reuses) a session instead of resuming one.
#[derive(Debug, Clone)]
enum FreshCause {
    /// The heartbeat has no saved conversation.
    NoSavedSession,
    /// Its saved conversation has no transcript; the id was cleared.
    GhostCleared,
    /// Its session (live or saved) is stale and is replaced.
    Stale(crate::hb_stale::Stale),
}

impl FreshCause {
    fn words(&self) -> String {
        match self {
            FreshCause::NoSavedSession => "no saved session".to_string(),
            FreshCause::GhostCleared => "transcript missing (ghost id cleared)".to_string(),
            FreshCause::Stale(s) => s.detail.clone(),
        }
    }
}

/// 0073 — resolve the command the ResumeAndFire branch spawns when the
/// heartbeat carries a `session_provider` override. Pure, so the
/// override policy is unit-testable:
///
/// - `None`/no override → the workspace default agent's resolved
///   command, unchanged (pre-0073 behavior).
/// - override matches the default agent's provider → keep the default
///   resolution (preserves the preset's args/env/readiness).
/// - override differs → the override provider's bare binary from the
///   adapter table (no preset args — the saved session belongs to a
///   different provider than the workspace's preset, so the preset's
///   flags don't apply; claude-specific flags are re-added by
///   `plan_resume_fire`'s claude arm when the override IS claude).
/// - override unknown to the adapter table → the default resolution
///   (the on-disk probe already returned `false` for an unknown
///   provider, so the planner self-heals to a fresh fire and this
///   value is never used for a resume).
pub fn resolve_session_provider_command(
    session_provider: Option<&str>,
    resolved_default: &k2_core::workspace::agent_resolve::ResolvedAgentCommand,
) -> k2_core::workspace::agent_resolve::ResolvedAgentCommand {
    use k2_core::workspace::provider_resume as pr;
    let Some(provider) = session_provider.filter(|s| !s.is_empty()) else {
        return resolved_default.clone();
    };
    // Default agent already speaks this provider — keep its preset.
    if pr::provider_resume_for_command(&resolved_default.command)
        .map(|a| a.provider == provider)
        .unwrap_or(false)
    {
        return resolved_default.clone();
    }
    match pr::provider_resume_for_provider(provider) {
        Some(adapter) => k2_core::workspace::agent_resolve::ResolvedAgentCommand {
            command: adapter.command.to_string(),
            args: Vec::new(),
            preset_id: None,
            source: resolved_default.source.clone(),
            danger_flags: None,
            env: None,
            readiness: None,
        },
        None => resolved_default.clone(),
    }
}

/// A candidate live PTY surfaced to the decision planner. Decouples the
/// pure branch-selection logic from the concrete `session_lookup`
/// machinery so the heartbeat-safety decision is unit-testable without
/// spawning a real child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCandidate {
    /// k2so session id of the matched PTY.
    pub session_id: String,
    /// Whether the matched PTY's child process is still alive. A reaped
    /// (dismiss-reap) or zombie PTY reports `false` and MUST NOT be
    /// chosen for inject.
    pub child_alive: bool,
}

/// Inputs to the pure heartbeat-launch decision planner. Mirrors the
/// branch-selection inputs `smart_launch` reads off the DB row +
/// session map, minus the spawn/inject side effects.
#[derive(Debug, Clone)]
pub struct LaunchInputs {
    /// `agent_heartbeats.last_session_id` (None/"" → no saved session).
    pub saved_session_id: Option<String>,
    /// The PTY resolved from the row's stamped `active_terminal_id`, if
    /// the id parsed AND the v2 map still holds it. None when the row
    /// has no stamp, the stamp is unparseable, or the session was
    /// already unregistered (e.g. by the dismiss-reap v2/close).
    pub active_terminal_candidate: Option<LiveCandidate>,
    /// The PTY found by argv-scan (`--resume`/`--session-id <saved>`),
    /// if any is registered. The dismiss-reap path unregisters the
    /// session, so this is None after a reap.
    pub argv_scan_candidate: Option<LiveCandidate>,
    /// Whether the saved session's JSONL exists on disk. False → the
    /// ghost is cleared and we fall through to a fresh fire.
    pub saved_jsonl_exists: bool,
}

/// Pure heartbeat-launch branch selection. Extracted from
/// `smart_launch` so the dismiss-reap safety invariant — a
/// reaped/dead/zombie PTY must NOT be chosen for Branch 2 (inject) —
/// is asserted directly against the decision rather than indirectly
/// through spawn side effects.
///
/// Maps to the legacy four-branch tree:
///   • no saved session                          → `FreshFire`        (Branch 1)
///   • stamped active_terminal_id, child alive    → `Inject`          (Branch 2a)
///   • argv-scan match, child alive               → `Inject`          (Branch 2b)
///   • saved session, JSONL missing               → `FreshFire`       (self-heal)
///   • saved session, no live PTY, JSONL present  → `ResumeAndFire`   (Branch 3)
///
/// CRITICAL: a candidate with `child_alive == false` is treated as
/// absent — it can never produce `Inject`. This is what makes the
/// reap-then-heartbeat sequence resume (Branch 3) instead of writing a
/// WAKEUP into a dead PTY.
pub fn plan_launch_decision(inputs: &LaunchInputs) -> LaunchDecision {
    // Branch 1: no saved session — fresh fire.
    let Some(session_id) = inputs
        .saved_session_id
        .as_deref()
        .filter(|s| !s.is_empty())
    else {
        return LaunchDecision::FreshFire;
    };

    // Branch 2a: stamped active_terminal_id, but only if its child is
    // alive. A reaped/zombie PTY is treated as absent.
    if let Some(cand) = &inputs.active_terminal_candidate {
        if cand.child_alive {
            return LaunchDecision::Inject {
                target_session_id: cand.session_id.clone(),
            };
        }
    }

    // Branch 2b: argv-scan match, same liveness gate.
    if let Some(cand) = &inputs.argv_scan_candidate {
        if cand.child_alive {
            return LaunchDecision::Inject {
                target_session_id: cand.session_id.clone(),
            };
        }
    }

    // Self-heal: saved session whose JSONL was never written → fresh.
    if !inputs.saved_jsonl_exists {
        return LaunchDecision::FreshFire;
    }

    // Branch 3: saved session, no live PTY, JSONL present — resume.
    LaunchDecision::ResumeAndFire {
        claude_session_id: session_id.to_string(),
    }
}

// ── Implementation ───────────────────────────────────────────────────

fn resolve_row(
    project_path: &str,
    name: &str,
) -> Result<(AgentHeartbeat, String, String), serde_json::Value> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let project_id = resolve_project_id(&conn, project_path).ok_or_else(|| {
        error_value("error", &format!("project not found: {project_path}"), name)
    })?;
    let hb = AgentHeartbeat::get_by_name(&conn, &project_id, name).ok().flatten().ok_or_else(|| {
        error_value("error", &format!("no heartbeat named '{name}'"), name)
    })?;
    if hb.archived_at.is_some() {
        return Err(error_value("skipped_archived",
            &format!("heartbeat '{name}' is archived"), name));
    }
    // #70: DB-canonical name so a fileless configured workspace can still
    // fire a named heartbeat.
    let agent_name = resolve_agent_name(project_path).ok_or_else(|| {
        error_value("error", "no scheduleable agent in this workspace", name)
    })?;
    Ok((hb, agent_name, project_id))
}

fn find_live_for_resume(session_id: &str) -> Option<(String, session_lookup::LiveSession)> {
    // Walk every live session in the daemon's two maps; collect every
    // PTY whose args claim ownership of this session_id via either:
    //
    //   --session-id <uuid>   pinned at spawn time (fresh fire path,
    //                         post-P6 default — eliminates the
    //                         deferred-save race)
    //   --resume <uuid>       attached on a resume_and_fire branch,
    //                         on the user's tab, or any subsequent
    //                         interactive resume
    //
    // Multiple PTYs CAN match (e.g. user opens a tab on a session
    // that was just resumed by cron, or has multiple tabs). When that
    // happens we prefer `tab-*` agent names — those are tabs the user
    // is actively watching in the UI — over `__lead__` / agent-named
    // sessions, which are daemon-internal PTYs the user never sees.
    // Without this preference, inject writes into a hidden PTY and
    // the user wonders where their wakeup went.
    let mut matches: Vec<(String, session_lookup::LiveSession)> = Vec::new();
    for (agent, live) in session_lookup::snapshot_all() {
        // Slice 3b: grammar-aware match (adds pi's `--session`, codex's
        // leading `resume <id>` subcommand, `-r`) — strictly widens the
        // old `--session-id`/`--resume` pair scan.
        let found = k2_core::workspace::provider_resume::argv_references_session(
            &live.args(),
            session_id,
        );
        // 0.39.x dismiss-reap safety: only argv-matched PTYs whose
        // child is actually alive count. A registered-but-dead session
        // (ChildExit observed, unregister not yet run) must NOT be
        // chosen for inject — fall through to Branch 3 (resume) instead.
        if found && live.is_child_alive() {
            matches.push((agent, live));
        }
    }
    // Stable sort: tab-* first (rank 0), everything else (rank 1).
    matches.sort_by_key(|(agent, _)| if agent.starts_with("tab-") { 0 } else { 1 });
    matches.into_iter().next()
}

fn run_fresh_fire(
    project_path: &str,
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    wakeup_abs: &Path,
    catchup_of: Option<&str>,
    cause: FreshCause,
) -> serde_json::Value {
    let Some(delivery) = row_delivery(hb, wakeup_abs) else {
        return skip_unavailable_wakeup(project_id, agent_name, hb, wakeup_abs);
    };
    let prompt = delivery.prompt.clone();

    // 0.46.9: a live session already under the heartbeat's key would take
    // this wake (a reuse never runs the login pick). Check it first; a
    // stale one is replaced.
    let key = hb_session_key(project_id, &hb.name);
    let stale = match &cause {
        FreshCause::Stale(s) => Some(s.clone()),
        _ => crate::v2_session_map::lookup_by_agent_name(&key)
            .filter(|live| live.is_child_alive())
            .and_then(|live| {
                crate::hb_stale::check_live(project_id, &key, &live, hb.last_session_id.as_deref())
            }),
    };
    if stale.is_some() {
        // The replacement never resumes the stale conversation.
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = AgentHeartbeat::clear_session_id(&conn, project_id, &hb.name);
    }
    let why = match &stale {
        Some(s) => s.detail.clone(),
        None => cause.words(),
    };

    // 0.37.0: every daemon-driven heartbeat fresh-fire goes through
    // v2 via `wake_headless::spawn_wake_headless`. The
    // `use_session_stream` column-driven branching (legacy
    // SessionStreamSession or in-process Alacritty Legacy) is
    // retired — both legacy backends are mothballed for headless
    // wakes. The `--print` semantics, `--session-id` pinning, DB
    // writes (workspace_sessions lock, heartbeat last_session_id +
    // active_terminal_id), and HookEvent emission are unchanged.
    //
    // 0.45.6 (GH #61): the confirmed variant returns only once the wake
    // prompt was written into the live agent through the guarded `k2 msg`
    // path; `fired` is recorded only then.
    let result = crate::wake_headless::spawn_wake_headless_confirmed(
        agent_name,
        project_path,
        &prompt,
        Some(&hb.name),
        stale.is_some(),
    );

    // A restart says so in the fire record's first words, success or not.
    let lead = match &stale {
        Some(s) => format!("{} ({why}); ", s.reason.restart_note()),
        None => String::new(),
    };
    let fail = |msg: String| {
        if let Some(s) = &stale {
            note_restart_activity(project_id, &hb.name, s, Some(msg.as_str()));
        }
        record_fire_failure(project_id, agent_name, hb, &format!("{lead}{msg}"))
    };

    match result {
        Ok(fired) => {
            // A replacement that fails at once (it exits, or its first
            // turn is the same limit or sign-in error) is a failed fire.
            if stale.is_some() {
                if let Err(e) = confirm_restart(&fired) {
                    return fail(format!("the new session {e}; {}", delivery.audit_note()));
                }
            }
            if let Some(s) = &stale {
                note_restart_activity(project_id, &hb.name, s, None);
            }
            crate::active_reaper::note_workspace_need(project_id);
            stamp_fired_and_release(project_id, &hb.name);
            let (outcome, branch) = match (&stale, fired.reused) {
                (Some(s), _) => (s.reason.restart_note(), "restarted"),
                (None, true) => ("delivered into live session", "reused_live"),
                (None, false) => ("delivered", "fresh_fire"),
            };
            k2_core::log_debug!(
                "[heartbeat] hb={} project={} {outcome} ({why}) session={}",
                hb.name,
                project_id,
                fired.terminal_id
            );
            let decision = write_fired_audit(project_id, agent_name, hb,
                &format!("smart_launch: {outcome} ({why}); session {}; {}",
                    fired.terminal_id, delivery.audit_note()),
                catchup_of);
            serde_json::json!({
                "success": true,
                "decision": decision,
                "branch": branch,
                "outcome": outcome,
                "restartReason": stale.as_ref().map(|s| s.reason.code()),
                "name": hb.name,
                "agent": agent_name,
                "terminalId": fired.terminal_id,
                "reused": fired.reused,
                "wakePrompt": delivery.to_json(),
            })
        }
        Err(crate::wake_headless::WakeFireError::SpawnFailed(e)) => {
            fail(format!("fresh fire spawn failed: {e}"))
        }
        Err(e @ crate::wake_headless::WakeFireError::NotDelivered { .. }) => {
            fail(format!("fresh fire: {e}; {}", delivery.audit_note()))
        }
    }
}

/// How long a replacement session is watched for an at-once failure.
fn restart_confirm_window() -> std::time::Duration {
    if crate::wake_headless::test_command().is_some() {
        std::time::Duration::from_millis(1200)
    } else {
        std::time::Duration::from_secs(8)
    }
}

/// 0.46.9: after a restart, watch the new session briefly. `Err` when it
/// exits at once or its first turn is a limit or sign-in error (the new
/// token is out too): the fire is then a failure, never `fired`.
fn confirm_restart(fired: &crate::wake_headless::WakeFired) -> Result<(), String> {
    let sid = k2_core::session::SessionId::parse(&fired.terminal_id)
        .ok_or_else(|| "has an unreadable id".to_string())?;
    let deadline = std::time::Instant::now() + restart_confirm_window();
    loop {
        let Some(live) = crate::v2_session_map::lookup_by_session_id(&sid) else {
            return Err("exited at once".to_string());
        };
        if !live.is_child_alive() {
            return Err("exited at once".to_string());
        }
        if let Some(conv) = fired.conversation_id.as_deref() {
            let tool = live
                .program
                .as_deref()
                .and_then(k2_core::llm_accounts::Tool::from_command);
            if tool == Some(k2_core::llm_accounts::Tool::Claude) {
                let first = crate::hb_stale::started_on(&sid).and_then(|s| s.home);
                let mut homes: Vec<std::path::PathBuf> = first.into_iter().collect();
                homes.push(k2_core::llm_accounts::store::live_home(k2_core::llm_accounts::Tool::Claude).0);
                if let Some(r) = crate::hb_stale::transcript_verdict(conv, &homes) {
                    return Err(format!("hit an error at once ({})", r.code()));
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// The agent-visible line (`k2 activity`) for a heartbeat restart.
fn note_restart_activity(
    project_id: &str,
    name: &str,
    stale: &crate::hb_stale::Stale,
    failed: Option<&str>,
) {
    let summary = match failed {
        None => format!(
            "Heartbeat {name}: {} ({}). Its old session was stopped and a new one took the wake.",
            stale.reason.restart_note(),
            stale.detail
        ),
        Some(e) => format!(
            "Heartbeat {name}: {} ({}), but the new session failed: {e}",
            stale.reason.restart_note(),
            stale.detail
        ),
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::log_activity(
        &conn,
        project_id,
        Some("heartbeat"),
        "heartbeat.restarted",
        None,
        None,
        None,
        Some(&summary),
    );
}

/// `k2 heartbeat restart <name>` (0.46.9): stop THIS workspace's heartbeat
/// session so its next fire starts a new one (which runs the login pick).
/// The workspace is `project_path`, which the route takes from the
/// caller's token for an agent (never from an argument), so an agent can
/// only ever restart its own workspace's heartbeats.
///
/// Kills and unregisters the terminal under `<project_id>:hb:<name>`
/// (that clears the row's `active_terminal_id`), and clears
/// `last_session_id`. A person's chat tab is never touched. `hb:<name>`
/// (the address `k2 sessions` prints) reads as `<name>`. Returns the
/// answer JSON and the History line; `Err` = the dispatch's error text.
pub fn restart_session(project_path: &str, raw_name: &str) -> Result<(serde_json::Value, String), String> {
    let raw = raw_name.trim();
    let name = raw.strip_prefix("hb:").unwrap_or(raw).trim();
    if name.is_empty() || name.contains(':') || name.contains('/') {
        return Err(format!(
            "not_a_heartbeat: '{raw}' is not a heartbeat name. Name one from \
             {CLI_NAME} heartbeat schedule list (this workspace's only; a person adds \
             --workspace <ws> for another workspace's)"
        ));
    }
    let (project_id, row) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let project_id = resolve_project_id(&conn, project_path)
            .ok_or_else(|| format!("Project not found: {project_path}"))?;
        let row = AgentHeartbeat::get_by_name(&conn, &project_id, name)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| k2_core::heartbeats::no_such_heartbeat(name))?;
        (project_id, row)
    };
    let key = hb_session_key(&project_id, &row.name);
    let chosen = row.session_provider.as_deref().is_some_and(|p| !p.trim().is_empty());
    let stopped = {
        // Same single-flight a fire's spawn takes, so no spawn lands
        // between the kill and the clears below.
        let lock = crate::spawn::canonical_spawn_lock(&key);
        let _g = lock.lock();
        let stopped = crate::v2_session_map::unregister(&key).map(|s| s.session_id.to_string());
        let db = k2_core::db::shared();
        let conn = db.lock();
        // A chosen session (`k2 heartbeat session <n> --set`) is the
        // person's pick: kept. Only the heartbeat's own conversation goes.
        if !chosen {
            let _ = AgentHeartbeat::clear_session_id(&conn, &project_id, &row.name);
        }
        let _ = AgentHeartbeat::clear_active_terminal_id(&conn, &project_id, &row.name);
        stopped
    };
    let cleared = if chosen { None } else { row.last_session_id.clone().filter(|s| !s.is_empty()) };
    crate::session_events::emit_heartbeat_live(project_path, &project_id, &row.name, false);
    let history = match (&stopped, &cleared) {
        (Some(t), _) if chosen => format!("session restarted: stopped {t}; the chosen session is kept"),
        (Some(t), _) => format!("session restarted: stopped {t}; the next fire starts a new session"),
        (None, Some(_)) => "session restarted: none was running; saved conversation cleared, the next fire starts a new session".to_string(),
        (None, None) => "session restarted: none was running and none was saved".to_string(),
    };
    {
        let actor = crate::heartbeat_routes::request_actor();
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::log_activity(
            &conn,
            &project_id,
            actor.as_deref().or(Some("heartbeat")),
            "heartbeat.restarted",
            None,
            None,
            None,
            Some(&format!("Heartbeat {}: {history}", row.name)),
        );
    }
    let v = serde_json::json!({
        "success": true,
        "name": row.name,
        "stopped": stopped.is_some(),
        "terminalId": stopped,
        "clearedSessionId": cleared,
        "keptChosenSession": chosen,
        "next": if chosen {
            concat!("the next fire resumes the chosen session (", cli_name!(), " heartbeat session)")
        } else {
            "the next fire starts a new session"
        },
    });
    Ok((v, history))
}

/// 0.37.8 — opt-in branch when `hb.use_workspace_session = true`.
/// Delegates to `workspace_msg::deliver_live` so the WAKEUP.md prompt
/// lands in the workspace's pinned chat session (same JSONL the chat
/// tab attaches to) instead of the heartbeat's own saved session.
///
/// All four cascade branches (live PTY inject / argv-scan / resume +
/// fire / fresh fire) are inherited from `deliver_live`, keyed on
/// `workspace_sessions` columns rather than `workspace_heartbeats`.
fn run_workspace_session_delivery(
    project_path: &str,
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    wakeup_abs: &Path,
    catchup_of: Option<&str>,
) -> serde_json::Value {
    let Some(delivery) = row_delivery(hb, wakeup_abs) else {
        return skip_unavailable_wakeup(project_id, agent_name, hb, wakeup_abs);
    };

    // 0.38.6: heartbeat-initiated delivery is internal-to-daemon, not
    // a user-typed `k2 msg` call. Sender identity is "heartbeat"
    // so the wake prompt arrives in the recipient PTY tagged with a
    // clear origin. The workspace token can be the project path
    // directly (it's already a registered project).
    // Heartbeat wake prompts carry no slash-command (empty `command`).
    // Issue #9: heartbeats are the canonical wake initiator — they MUST
    // wake a dormant canonical session (that's the whole point of the
    // schedule firing), so pass `wake: true` with the default bounded
    // readiness timeout.
    // A prompt left open holds one copy of this, not one per fire.
    let result = crate::held_messages::once(&delivery.prompt, || if hb.kind != k2_core::db::schema::HEARTBEAT_KIND {
        // W14: one stamp, not `[from heartbeat] [reminder:…]`. The live
        // path frames the note as `[from <stamp>] <text>`, so the stamp
        // moves into `from` (the sources pattern, `sources::wake::live_text`).
        let (stamp, text) = split_reminder_stamp(&delivery.prompt);
        crate::workspace_msg::deliver_live_with_via(
            project_path,
            text,
            stamp,
            "",
            true,
            crate::workspace_msg::DEFAULT_WAKE_TIMEOUT,
            if hb.is_reminder() { "reminder" } else { "mail" },
        )
    } else {
        crate::workspace_msg::deliver_live(
            project_path,
            &delivery.prompt,
            "heartbeat",
            "",
            true,
            crate::workspace_msg::DEFAULT_WAKE_TIMEOUT,
        )
    });

    if result.success {
        crate::active_reaper::note_workspace_need(project_id);
        let branch = result
            .branch
            .clone()
            .unwrap_or_else(|| "workspace_session".to_string());
        let target_id = result
            .target_session_id
            .clone()
            .unwrap_or_default();
        stamp_fired_and_release(project_id, &hb.name);
        let decision = write_fired_audit(project_id, agent_name, hb,
            &format!("smart_launch (use_workspace_session): {branch} → {target_id}; {}",
                delivery.audit_note()),
            catchup_of);
        serde_json::json!({
            "success": true,
            "decision": decision,
            "branch": format!("workspace_session:{branch}"),
            "name": hb.name,
            "agent": agent_name,
            "targetSessionId": target_id,
            "wakePrompt": delivery.to_json(),
        })
    } else {
        // Compose a single audit string from the canonical reason +
        // hint so operators see both in one line.
        let reason = result
            .reason
            .as_deref()
            .unwrap_or("workspace_session delivery failed");
        let hint = result.hint.as_deref().unwrap_or("");
        let audit_msg = if hint.is_empty() {
            reason.to_string()
        } else {
            format!("{reason}: {hint}")
        };
        record_fire_failure(project_id, agent_name, hb, &audit_msg)
    }
}

fn run_inject(
    project_path: &str,
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    wakeup_abs: &Path,
    session_id: &str,
    _live_agent: String,
    live: session_lookup::LiveSession,
    catchup_of: Option<&str>,
) -> serde_json::Value {
    let delivery = if hb.kind != k2_core::db::schema::HEARTBEAT_KIND {
        match row_delivery(hb, wakeup_abs) {
            Some(d) => d,
            None => return skip_unavailable_wakeup(project_id, agent_name, hb, wakeup_abs),
        }
    } else {
        let body_raw = match std::fs::read_to_string(wakeup_abs) {
            Ok(s) => s,
            // A WAKEUP.md that can't be read is a skip, never a failure
            // that could count toward an auto-disable.
            Err(_) => return skip_unavailable_wakeup(project_id, agent_name, hb, wakeup_abs),
        };
        let body = wake::strip_frontmatter(&body_raw);
        let body_trimmed = body.trim();
        if body_trimmed.is_empty() {
            // S5 HB33: empty is a wait, not a failure (no backoff, no
            // failure count). The helper sees the empty file and answers
            // `wakeup_empty` without disabling.
            return skip_unavailable_wakeup(project_id, agent_name, hb, wakeup_abs);
        }
        // 0.45.6: a long body goes as a pointer to the file, never pasted
        // where the TUI could keep only its tail.
        wake::wake_delivery_for_body(body_trimmed.to_string(), wakeup_abs, &hb.name)
    };

    // 0.45.6: the same locked, framed inject `k2 msg` uses (was a raw
    // write + 150ms + CR that raced a human composer and could not tell
    // a dead child from a delivered prompt). Not delivered → a recorded
    // failure, never `fired` (GH #61).
    if let Err(reason) = crate::workspace_msg::deliver_heartbeat_wake(&live, &delivery.prompt, None)
    {
        return record_fire_failure(
            project_id, agent_name, hb,
            &format!(
                "inject into live session {}: wake prompt not delivered ({reason}); {}",
                live.session_id(),
                delivery.audit_note()
            ),
        );
    }

    crate::active_reaper::note_workspace_need(project_id);
    stamp_fired_and_release(project_id, &hb.name);
    let target_id = live.session_id().to_string();

    // Stamp `active_terminal_id` on the heartbeat row — the live PTY
    // we just injected into is now the canonical "live" PTY for this
    // heartbeat. Future openHeartbeatTab calls will surface this PTY
    // directly instead of spawning a fresh resume. See migration 0036.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = AgentHeartbeat::save_active_terminal_id(
            &conn, project_id, &hb.name, &target_id,
        );
    }
    // #677.1 — heartbeat is now live (injected into an existing PTY).
    // Pass the project path: an empty workspacePath is not delivered
    // to a `?path=` subscriber.
    crate::session_events::emit_heartbeat_live(project_path, project_id, &hb.name, true);

    let decision = write_fired_audit(project_id, agent_name, hb,
        &format!("smart_launch: injected into live session {target_id}; {}",
            delivery.audit_note()),
        catchup_of);
    serde_json::json!({
        "success": true,
        "decision": decision,
        "branch": "injected",
        "name": hb.name,
        "agent": agent_name,
        "claudeSessionId": session_id,
        "targetSessionId": target_id,
        "wakePrompt": delivery.to_json(),
    })
}

/// How the wakeup prompt reaches a resumed session
/// ([`plan_resume_fire`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumePromptDelivery {
    /// Claude's `--print` one-shot: the prompt rides argv as the
    /// positional user turn; claude responds + exits (ephemeral PTY).
    PositionalArg,
    /// Every other known provider: interactive resume, prompt written
    /// into the PTY after a startup settle (the same two-phase write
    /// `wake_headless` uses). No flags are invented.
    PtyWrite(String),
}

/// Pure argv assembly for the ResumeAndFire branch (Slice 3b).
///
/// - claude → BYTE-IDENTICAL to the pre-Slice-3 hardcode:
///   `<preset args> --dangerously-skip-permissions? --print --resume
///   <sid> <prompt>` (the skip flag is guaranteed once, claude-only),
///   delivered positionally.
/// - any other provider with a ProviderResume adapter → the adapter's
///   own resume grammar (`grok --resume <sid>`, `codex resume <sid>`,
///   `pi --session <sid>`), spawned interactively with the prompt
///   PTY-written post-spawn.
/// - unknown provider → `None`; the caller degrades to a fresh fire
///   (the Slice-2 gate behavior, now scoped to genuinely unknown
///   commands like hermes).
pub fn plan_resume_fire(
    resolved: &k2_core::workspace::agent_resolve::ResolvedAgentCommand,
    session_id: &str,
    prompt: &str,
) -> Option<(Vec<String>, ResumePromptDelivery)> {
    if resolved.is_claude() {
        // Resume + --print: rejoin the saved conversation, deliver the
        // wakeup as the next user turn, claude responds + exits. PTY is
        // ephemeral so it doesn't accumulate stale entries in the
        // daemon session map. Base args come from the resolved preset
        // (so a customized claude preset keeps its flags); headless
        // fires can't answer permission prompts, so the skip flag is
        // guaranteed (CLAUDE-ONLY — never invented for others).
        let mut args = resolved.args.clone();
        k2_core::workspace::agent_resolve::ensure_flag(
            &mut args,
            "--dangerously-skip-permissions",
        );
        args.extend([
            "--print".to_string(),
            "--resume".to_string(),
            session_id.to_string(),
            prompt.to_string(),
        ]);
        return Some((args, ResumePromptDelivery::PositionalArg));
    }
    let adapter = k2_core::workspace::provider_resume::provider_resume_for_command(
        &resolved.command,
    )?;
    Some((
        adapter.resume_args(&resolved.args, session_id),
        ResumePromptDelivery::PtyWrite(prompt.to_string()),
    ))
}

#[allow(clippy::too_many_arguments)]
fn run_resume_and_fire(
    project_path: &str,
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    wakeup_abs: &Path,
    session_id: &str,
    resolved: &k2_core::workspace::agent_resolve::ResolvedAgentCommand,
    catchup_of: Option<&str>,
) -> serde_json::Value {
    let Some(delivery) = row_delivery(hb, wakeup_abs) else {
        return skip_unavailable_wakeup(project_id, agent_name, hb, wakeup_abs);
    };

    // Slice 3b: the resume argv + prompt-delivery mode come from the
    // provider adapter (claude byte-identical; other known providers
    // resume interactively in their own grammar). A resolved default
    // with NO adapter (hermes, custom commands) can't resume the saved
    // session — degrade to a fresh fire, exactly the Slice-2 gate.
    let Some((args, prompt_delivery)) = plan_resume_fire(resolved, session_id, &delivery.prompt)
    else {
        return run_fresh_fire(project_path, project_id, agent_name, hb, wakeup_abs, catchup_of,
            FreshCause::NoSavedSession);
    };

    // 0.37.8 — register the resumed PTY under the heartbeat's own
    // canonical key (`<project_id>:hb:<name>`) so it doesn't collide
    // with the chat tab's bare-`<project_id>` slot. See the matching
    // override in `wake_headless::spawn_wake_headless`.
    let canonical_key_override = if !hb.name.is_empty() {
        Some(format!("{project_id}:hb:{}", hb.name))
    } else {
        None
    };
    // project_id is already a function parameter; no need to look it up.
    let outcome = crate::spawn::spawn_agent_session_v2_blocking(
        crate::spawn::SpawnWorkspaceSessionRequest {
            agent_name: agent_name.to_string(),
            project_id: Some(project_id.to_string()),
            cwd: project_path.to_string(),
            command: Some(resolved.command.clone()),
            args: Some(args),
            cols: 120,
            rows: 38,
            canonical_key: canonical_key_override,
            // W2: the resolved preset's migration-0070 env.
            env: resolved.env_map(),
            // the preset's env is owner-set (R8)
            env_owner_set: true,
            launch_prompt: None,
            label: None,
        },
    );

    match outcome {
        Ok(out) => {
            // 0.37.8 — heartbeat fires don't touch workspace_sessions;
            // that row is the chat tab's lane. The pre-fix
            // `k2_agents_lock` call stamped the chat tab's
            // `active_terminal_id` to the heartbeat PTY id and
            // contributed to the lane collapse. Heartbeat's
            // `active_terminal_id` is stamped below on
            // `workspace_heartbeats` only.

            // Stamp `active_terminal_id` so openHeartbeatTab can attach
            // a tab to this newly-spawned PTY without spawning a second
            // resume. See migration 0036 + the heartbeat-active-session
            // PRD.
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                let _ = AgentHeartbeat::save_active_terminal_id(
                    &conn, project_id, &hb.name, &out.session_id.to_string(),
                );
            }
            // #677.1 — heartbeat just went live (fresh PTY spawned).
            crate::session_events::emit_heartbeat_live(
                project_path, project_id, &hb.name, true,
            );
            // Surface the new PTY to any attached UI so a tab gets
            // created (gated by show_heartbeat_sessions on the
            // renderer side per P2.6).
            k2_core::agent_hooks::emit(
                k2_core::agent_hooks::HookEvent::CliTerminalSpawnBackground,
                serde_json::json!({
                    "terminalId": out.session_id.to_string(),
                    "command": resolved.command.as_str(),
                    "cwd": project_path,
                    "projectPath": project_path,
                    "agentName": agent_name,
                    "heartbeatName": hb.name,
                }),
            );
            // Slice 3b — non-claude resume is interactive; deliver the
            // wakeup into the freshly-resumed PTY. 0.45.6: through the
            // guarded `k2 msg` path (readiness + quiescence + locked
            // inject), synchronously, and `fired` only once it landed
            // (GH #61). Claude's --print path carried the prompt
            // positionally (argv) and skips this.
            if let ResumePromptDelivery::PtyWrite(prompt) = prompt_delivery {
                let delivered = match crate::v2_session_map::lookup_by_session_id(&out.session_id)
                {
                    Some(session) => {
                        let provider =
                            k2_core::workspace::provider_resume::provider_resume_for_command(
                                &resolved.command,
                            )
                            .map(|p| p.provider)
                            .unwrap_or("");
                        let profile =
                            k2_core::workspace::provider_resume::resolve_injection_profile(
                                resolved.readiness.as_deref(),
                                provider,
                            );
                        crate::workspace_msg::deliver_heartbeat_wake(
                            &session_lookup::LiveSession(session),
                            &prompt,
                            Some((&profile, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT)),
                        )
                    }
                    None => Err("session_lookup_miss"),
                };
                if let Err(reason) = delivered {
                    return record_fire_failure(
                        project_id, agent_name, hb,
                        &format!(
                            "resume: wake prompt not delivered to session {} ({reason}); {}",
                            out.session_id,
                            delivery.audit_note()
                        ),
                    );
                }
            }
            crate::active_reaper::note_workspace_need(project_id);
            stamp_fired_and_release(&project_id, &hb.name);
            let decision = write_fired_audit(project_id, agent_name, hb,
                &format!("smart_launch: resumed session, fired wakeup; {}",
                    delivery.audit_note()),
                catchup_of);
            serde_json::json!({
                "success": true,
                "decision": decision,
                "branch": "resume_and_fire",
                "name": hb.name,
                "agent": agent_name,
                "claudeSessionId": session_id,
                "targetSessionId": out.session_id.to_string(),
                "wakePrompt": delivery.to_json(),
            })
        }
        Err(e) => record_fire_failure(
            project_id, agent_name, hb, &format!("resume spawn failed: {e}"),
        ),
    }
}

// ── Failure policy (backoff + auto-disable) ────────────────────────

/// Consecutive failed fire-attempts before a heartbeat is auto-disabled
/// (owner decision: 5). A success resets the counter; a manual
/// re-enable clears the disabled state.
pub(crate) const MAX_CONSECUTIVE_FAILURES: i64 = 5;

/// Backoff base: after the Nth consecutive failure the next retry is
/// `base * 2^(N-1)` seconds out (1/2/4/8 min for N=1..4), capped below.
const FAILURE_BACKOFF_BASE_SECS: i64 = 60;
const FAILURE_BACKOFF_CAP_SECS: i64 = 3600;

/// Central failure bookkeeping for every failed fire-attempt: release
/// the lease, write the `error` audit row, bump the consecutive-failure
/// counter with its exponential-backoff window, and — at
/// [`MAX_CONSECUTIVE_FAILURES`] — auto-disable the row with the
/// distinct `auto_disabled_failing` decision + `disabled_reason =
/// 'failures'` so the UI renders a "disabled after repeated failures"
/// badge. Replaces the pre-overhaul blind retry-every-tick-forever
/// (one `error` row per minute, indefinitely).
///
/// Returns the same error JSON the failure sites used to build, so
/// callers stay one-expression.
fn record_fire_failure(
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    reason: &str,
) -> serde_json::Value {
    record_fire_failure_in(
        &crate::heartbeat_turned_off::LiveEffects,
        project_id,
        agent_name,
        hb,
        reason,
        chrono::Utc::now().timestamp(),
    )
}

/// [`record_fire_failure`] with the Thread, bus and clock passed in
/// (tests).
///
/// 0.46.17: a failure on the LLM usage limit pauses the row until the
/// reset instead of counting toward the auto-disable, and an
/// auto-disable posts one notice on the agent's Thread
/// (`heartbeat_turned_off`).
pub(crate) fn record_fire_failure_in(
    fx: &dyn crate::heartbeat_turned_off::Effects,
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    reason: &str,
    now: i64,
) -> serde_json::Value {
    release_lease(project_id, &hb.name);

    if !hb.is_reminder() {
        if let Some(cause) = crate::heartbeat_turned_off::usage_cause(project_id, reason, now) {
            if let Some(p) = crate::heartbeat_turned_off::pause(fx, project_id, hb, cause, reason, now) {
                write_audit(project_id, agent_name, hb, "error", &format!("{reason} ({})", p.audit_note()));
                k2_core::log_debug!(
                    "[heartbeat] paused hb={} project={} on the usage limit until {}",
                    hb.name,
                    project_id,
                    k2_core::heartbeats::usage_pause::fmt(p.until)
                );
                return error_value("error", reason, &hb.name);
            }
        }
    }

    // The row was loaded at smart_launch entry and the in-flight lease
    // makes fire-attempts single-flight, so `hb.consecutive_failures`
    // is the authoritative prior count.
    let new_count = hb.consecutive_failures + 1;
    let backoff_secs = FAILURE_BACKOFF_BASE_SECS
        .saturating_mul(1i64 << (new_count - 1).clamp(0, 30))
        .min(FAILURE_BACKOFF_CAP_SECS);
    let next_retry = k2_core::heartbeats::usage_pause::fmt(now + backoff_secs);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = AgentHeartbeat::note_fire_failure(
            &conn, project_id, &hb.name, Some(&next_retry),
        );
        // A failure that isn't the limit ends a usage-limit pause.
        let _ = k2_core::heartbeats::usage_pause::clear(&conn, project_id, &hb.name);
    }
    write_audit(project_id, agent_name, hb, "error",
        &format!("{reason} (failure {new_count}/{MAX_CONSECUTIVE_FAILURES})"));

    if new_count >= MAX_CONSECUTIVE_FAILURES && hb.is_reminder() {
        // 0278: no `auto_disabled_failing` limbo. A reminder that can't be
        // delivered retires and tells its owner.
        let retired = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::heartbeats::reminders::retire(&conn, project_id, &hb.name, "failed", chrono::Utc::now())
        };
        match retired {
            Ok(0) => {}
            Ok(_) => {
                write_audit(project_id, agent_name, hb, "auto_disabled_failing",
                    &format!("reminder retired after {new_count} failed deliveries; last error: {reason}"));
                let path = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    k2_core::db::schema::Project::get(&conn, project_id).ok().map(|p| p.path)
                };
                if let Some(path) = path {
                    k2_core::heartbeats::reminders::post_note(
                        &path,
                        k2_core::heartbeats::reminders::NOTE_UNDELIVERABLE,
                        &k2_core::heartbeats::reminders::missed_note(hb, &format!("it couldn't be delivered ({reason})")),
                    );
                }
            }
            Err(e) => k2_core::log_debug!("[heartbeat] retire failed reminder {}: {e}", hb.name),
        }
    } else if new_count >= MAX_CONSECUTIVE_FAILURES {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = AgentHeartbeat::auto_disable(&conn, project_id, &hb.name, "failures");
        }
        let disable_reason = format!(
            "auto-disabled after {new_count} consecutive failed fire-attempts; \
             last error: {reason}. Turn it on again in Settings → Logs → Heartbeats to retry."
        );
        write_audit(project_id, agent_name, hb, "auto_disabled_failing", &disable_reason);
        k2_core::log_debug!(
            "[heartbeat] auto-disabled hb={} project={} after {} consecutive failures",
            hb.name,
            project_id,
            new_count
        );
        // 0.46.17: one notice on the agent's Thread (Turn it back on) and
        // the `heartbeat_turned_off` event.
        crate::heartbeat_turned_off::notify_disabled(fx, project_id, hb, new_count, reason);
    }

    error_value("error", reason, &hb.name)
}

/// Watchdog half of the spawn-timeout wedge fix (misfire study §1.6.2):
/// when a `smart_launch` outlives its deadline AND its grace period,
/// conditionally release the in-flight lease it is still holding so the
/// heartbeat isn't wedged until the next daemon restart. The release is
/// age-gated (`min_lease_age_secs`, derived from the attempt's actual
/// elapsed time) so a lease re-acquired by a LATER attempt is never
/// clobbered. No-op (returns false) when the hung spawn actually
/// finished and handled its own lease.
///
/// A real release counts as a failed fire-attempt — same audit +
/// backoff + auto-disable accounting as any other failure.
pub(crate) fn force_release_hung_lease(
    project_path: &str,
    hb_name: &str,
    min_lease_age_secs: i64,
) -> bool {
    let (hb, agent_name, project_id) = match resolve_row(project_path, hb_name) {
        Ok(t) => t,
        Err(e) => {
            k2_core::log_debug!(
                "[heartbeat] watchdog release skipped — row unresolvable: {e}"
            );
            return false;
        }
    };
    let cleared = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::release_lease_if_stale(
            &conn, &project_id, hb_name, min_lease_age_secs,
        )
        .unwrap_or(0)
    };
    if cleared == 0 {
        k2_core::log_debug!(
            "[heartbeat] watchdog release no-op for {hb_name} — lease already \
             handled (spawn finished or a newer attempt holds it)"
        );
        return false;
    }
    let _ = record_fire_failure(
        &project_id,
        &agent_name,
        &hb,
        &format!(
            "spawn hung for more than {min_lease_age_secs}s; \
             in-flight lease force-released by the watchdog"
        ),
    );
    // Heartbeat S3 (HB19/HB23): this failure runs outside smart_launch.
    crate::heartbeat_wait::refresh_and_emit(project_path);
    true
}

// ── Lease + stamp helpers ─────────────────────────────────────────

fn acquire_lease(project_id: &str, hb_name: &str, check: LeaseCheck<'_>) -> LeaseOutcome {
    let db = k2_core::db::shared();
    let conn = db.lock();
    match AgentHeartbeat::try_acquire_heartbeat_checked(&conn, project_id, hb_name, check) {
        Ok(o) => o,
        Err(e) => {
            k2_core::log_debug!("[heartbeat] lease claim for {hb_name} failed: {e}");
            LeaseOutcome::InFlight
        }
    }
}

/// HB16 — a launch that PANICKED (a `JoinError` in the scheduler's
/// fan-out) releases the in-flight lease and counts one failure, the
/// same as an error result, so the row is never wedged until the next
/// restart's sweep. Returns false when the row is gone.
pub fn release_after_panic(project_path: &str, hb_name: &str, panic_text: &str) -> bool {
    let (hb, agent_name, project_id) = match resolve_row(project_path, hb_name) {
        Ok(t) => t,
        Err(e) => {
            k2_core::log_debug!(
                "[heartbeat] panic release skipped for {hb_name} — row unresolvable: {e}"
            );
            return false;
        }
    };
    let _ = record_fire_failure(
        &project_id,
        &agent_name,
        &hb,
        &format!("launch panicked: {panic_text}"),
    );
    // Heartbeat S3 (HB19/HB23): this failure runs outside smart_launch.
    crate::heartbeat_wait::refresh_and_emit(project_path);
    true
}

fn release_lease(project_id: &str, hb_name: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = AgentHeartbeat::release_heartbeat_lease(&conn, project_id, hb_name);
}

/// Atomic stamp of `last_fired` + clear the in-flight lease. Called
/// only on successful spawn paths; the failure paths use
/// `release_lease` and leave `last_fired` untouched so the heartbeat
/// stays eligible for the next tick.
///
/// W9: a stamp that failed leaves `last_fired` unchanged, so the lease
/// re-check would let the fire happen again. That is worth a log line,
/// loudly, not a dropped Result.
pub(crate) fn stamp_fired_and_release(project_id: &str, hb_name: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    // 0.46.17: a fire that went through ends a usage-limit pause.
    let _ = k2_core::heartbeats::usage_pause::clear(&conn, project_id, hb_name);
    if let Err(e) = AgentHeartbeat::stamp_fired_and_release(&conn, project_id, hb_name) {
        k2_core::log_debug!(
            "[heartbeat] ERROR: could not stamp hb={hb_name} project={project_id} as fired: {e}; it may fire again"
        );
    }
}

/// Success-path audit: `fired` for an on-time fire, `fired_catchup`
/// (reason carries the originally-scheduled time) when the fire
/// recovers a missed occurrence. Returns the decision string so the
/// caller can mirror it in its response JSON.
fn write_fired_audit(
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    base_reason: &str,
    catchup_of: Option<&str>,
) -> &'static str {
    let (decision, reason) = match catchup_of {
        Some(t) => (
            "fired_catchup",
            format!("{base_reason} — catch-up of occurrence scheduled {t}"),
        ),
        None => ("fired", base_reason.to_string()),
    };
    write_audit(project_id, agent_name, hb, decision, &reason);
    decision
}

fn write_audit(
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    decision: &str,
    reason: &str,
) {
    let actor = fire_actor();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = HeartbeatFire::insert_with_actor(
        &conn, project_id, Some(agent_name), Some(&hb.name),
        &hb.frequency, decision, Some(reason),
        None, None, None, actor.as_deref(),
    );
}

/// What a fire sends: a reminder's line, or the heartbeat's WAKEUP.md.
fn row_delivery(hb: &AgentHeartbeat, wakeup_abs: &Path) -> Option<wake::WakeDelivery> {
    if hb.is_reminder() {
        return Some(reminder_delivery(hb));
    }
    if hb.is_mail_digest() {
        // Always inline, under the digest's own 3 KB cap: the 4096-byte
        // file pointer would hide the list.
        let prompt = crate::mail::watch::digest::prepared_prompt()?;
        let body_bytes = prompt.len();
        return Some(wake::WakeDelivery { prompt, mode: wake::WakePromptMode::Inline, body_bytes });
    }
    if let Some(found) = WHEN_FOUND.with(|c| c.borrow().clone()) {
        return when_delivery(wakeup_abs, &hb.name, &found);
    }
    wake::compose_wake_delivery_from_path(wakeup_abs, &hb.name)
}

/// A reminder is always inline: its body is capped well under the
/// file-pointer cutoff, and the agent needs the words, not a pointer.
fn reminder_delivery(hb: &AgentHeartbeat) -> wake::WakeDelivery {
    let prompt = k2_core::heartbeats::reminders::fire_prompt(hb, chrono::Utc::now());
    let body_bytes = prompt.len();
    wake::WakeDelivery { prompt, mode: wake::WakePromptMode::Inline, body_bytes }
}

/// `[stamp] text` → (`stamp`, `text`), for the live path's `[from …]` frame.
fn split_reminder_stamp(prompt: &str) -> (&str, &str) {
    prompt
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("] "))
        .unwrap_or(("k2", prompt))
}

fn error_value(decision: &str, reason: &str, name: &str) -> serde_json::Value {
    serde_json::json!({
        "success": false,
        "decision": decision,
        "reason": reason,
        "name": name,
    })
}

/// The fire found no wake text: WAKEUP.md is empty, missing or can't be
/// read. Nothing is turned off and no failure is counted.
///
/// - Empty (S5 HB33): the row stays enabled and waits; the launch says
///   `wakeup_empty`.
/// - Missing or unreadable: the launch is skipped with
///   `wakeup_unavailable`. A scheduled fire's slot stays due (`last_fired`
///   is not stamped), so the tick checks again and fires as soon as the
///   file can be read; the tick also keeps the outage's audit rows and its
///   one notice (`k2_core::heartbeats::wakeup_wait`).
///
/// Before, this turned the heartbeat off (`wakeup_missing`) on the first
/// read that failed, for any reason, with no notice. A field report had
/// every heartbeat on a box turned off that way during a short host
/// outage, and they stayed off for hours.
fn skip_unavailable_wakeup(
    project_id: &str,
    agent_name: &str,
    hb: &AgentHeartbeat,
    wakeup_abs: &Path,
) -> serde_json::Value {
    use k2_core::heartbeats::wait::{self, WakeupBody};
    release_lease(project_id, &hb.name);
    let reason = match wait::wakeup_body(wakeup_abs) {
        WakeupBody::Empty => {
            let detail = wait::WAKEUP_EMPTY_DETAIL;
            write_audit(project_id, agent_name, hb, wait::DECISION_WAKEUP_EMPTY, detail);
            return error_value(k2_core::heartbeats::WAIT_WAKEUP_EMPTY, detail, &hb.name);
        }
        WakeupBody::Missing => format!("WAKEUP.md not found at {}", hb.wakeup_path),
        WakeupBody::Unreadable | WakeupBody::Present => {
            format!("WAKEUP.md at {} can't be read", hb.wakeup_path)
        }
    };
    let reason = format!("{reason}; skipped, the heartbeat stays on and {PRODUCT_NAME} retries");
    write_audit(project_id, agent_name, hb, DECISION_WAKEUP_UNAVAILABLE, &reason);
    k2_core::log_debug!(
        "[heartbeat] skipped hb={} project={} agent={}: {}",
        hb.name,
        project_id,
        agent_name,
        reason
    );
    error_value(DECISION_WAKEUP_UNAVAILABLE, &reason, &hb.name)
}

/// Launch decision (and audit row) for a fire skipped because WAKEUP.md
/// is missing or can't be read. A skip, never a disable.
pub const DECISION_WAKEUP_UNAVAILABLE: &str = "skipped_wakeup_unavailable";

#[cfg(test)]
mod decision_tests {
    use super::*;

    fn alive(id: &str) -> LiveCandidate {
        LiveCandidate { session_id: id.to_string(), child_alive: true }
    }
    fn dead(id: &str) -> LiveCandidate {
        LiveCandidate { session_id: id.to_string(), child_alive: false }
    }

    /// Branch 1 — no saved session is a fresh fire regardless of the
    /// other inputs.
    #[test]
    fn no_saved_session_is_fresh_fire() {
        let inputs = LaunchInputs {
            saved_session_id: None,
            active_terminal_candidate: Some(alive("term-1")),
            argv_scan_candidate: Some(alive("term-2")),
            saved_jsonl_exists: true,
        };
        assert_eq!(plan_launch_decision(&inputs), LaunchDecision::FreshFire);
    }

    /// Branch 2a — a live stamped PTY injects.
    #[test]
    fn live_active_terminal_injects() {
        let inputs = LaunchInputs {
            saved_session_id: Some("claude-abc".into()),
            active_terminal_candidate: Some(alive("term-live")),
            argv_scan_candidate: None,
            saved_jsonl_exists: true,
        };
        assert_eq!(
            plan_launch_decision(&inputs),
            LaunchDecision::Inject { target_session_id: "term-live".into() },
        );
    }

    /// THE DISMISS-REAP INVARIANT: after a reap the session is
    /// unregistered, so BOTH candidates are None and the JSONL still
    /// exists on disk → the next fire MUST resume (Branch 3), never
    /// inject into the dead PTY.
    #[test]
    fn reaped_session_resumes_not_injects() {
        let inputs = LaunchInputs {
            saved_session_id: Some("claude-reaped".into()),
            active_terminal_candidate: None, // v2/close unregistered it
            argv_scan_candidate: None,       // gone from the map too
            saved_jsonl_exists: true,        // JSONL survives the reap
        };
        let decision = plan_launch_decision(&inputs);
        assert_eq!(
            decision,
            LaunchDecision::ResumeAndFire { claude_session_id: "claude-reaped".into() },
            "a reaped/dismissed session must resume via Branch 3, not inject into a dead PTY",
        );
        // Belt-and-suspenders: assert it is specifically NOT an inject.
        assert!(
            !matches!(decision, LaunchDecision::Inject { .. }),
            "reaped session decision must never be Inject (Branch 2)",
        );
    }

    /// DEFENSE-IN-DEPTH: even if a stale `active_terminal_id` still
    /// resolves a registered-but-DEAD (zombie) PTY, the liveness gate
    /// rejects it and we resume instead of injecting into the corpse.
    #[test]
    fn stale_dead_active_terminal_resumes_not_injects() {
        let inputs = LaunchInputs {
            saved_session_id: Some("claude-zombie".into()),
            active_terminal_candidate: Some(dead("term-corpse")),
            argv_scan_candidate: None,
            saved_jsonl_exists: true,
        };
        let decision = plan_launch_decision(&inputs);
        assert_eq!(
            decision,
            LaunchDecision::ResumeAndFire { claude_session_id: "claude-zombie".into() },
        );
        assert!(!matches!(decision, LaunchDecision::Inject { .. }));
    }

    /// A dead argv-scan candidate is likewise ignored (falls to resume).
    #[test]
    fn dead_argv_scan_candidate_resumes_not_injects() {
        let inputs = LaunchInputs {
            saved_session_id: Some("claude-x".into()),
            active_terminal_candidate: None,
            argv_scan_candidate: Some(dead("term-dead-argv")),
            saved_jsonl_exists: true,
        };
        let decision = plan_launch_decision(&inputs);
        assert!(!matches!(decision, LaunchDecision::Inject { .. }));
        assert_eq!(
            decision,
            LaunchDecision::ResumeAndFire { claude_session_id: "claude-x".into() },
        );
    }

    /// Self-heal: saved session whose JSONL was never written → fresh
    /// fire (no live PTY to inject into, nothing to resume).
    #[test]
    fn missing_jsonl_falls_to_fresh_fire() {
        let inputs = LaunchInputs {
            saved_session_id: Some("claude-ghost".into()),
            active_terminal_candidate: None,
            argv_scan_candidate: None,
            saved_jsonl_exists: false,
        };
        assert_eq!(plan_launch_decision(&inputs), LaunchDecision::FreshFire);
    }

    // ── plan_resume_fire — Slice 3b adapter-aware resume argv ────────

    use k2_core::workspace::agent_resolve::{ResolvedAgentCommand, ResolvedAgentSource};

    fn resolved_cmd(command: &str, args: &[&str]) -> ResolvedAgentCommand {
        ResolvedAgentCommand {
            command: command.to_string(),
            args: args.iter().map(|s| s.to_string()).collect(),
            preset_id: None,
            source: ResolvedAgentSource::FallbackClaude,
            danger_flags: None,
            env: None,
            readiness: None,
        }
    }

    /// CLAUDE PIN — the ResumeAndFire argv must stay byte-identical to
    /// the pre-Slice-3 hardcode, prompt delivered positionally.
    #[test]
    fn plan_resume_fire_claude_argv_is_byte_identical() {
        let r = resolved_cmd("claude", &["--dangerously-skip-permissions"]);
        let (args, delivery) =
            plan_resume_fire(&r, "SID-123", "WAKE BODY").expect("claude always plans");
        assert_eq!(
            args,
            vec![
                "--dangerously-skip-permissions".to_string(),
                "--print".to_string(),
                "--resume".to_string(),
                "SID-123".to_string(),
                "WAKE BODY".to_string(),
            ],
            "claude resume-and-fire argv must be byte-identical to pre-Slice-3"
        );
        assert_eq!(delivery, ResumePromptDelivery::PositionalArg);

        // A customized claude preset keeps its flags and the skip flag
        // is guaranteed exactly once.
        let r = resolved_cmd("claude", &["--model", "opus"]);
        let (args, _) = plan_resume_fire(&r, "S", "P").unwrap();
        assert_eq!(
            args,
            vec![
                "--model".to_string(),
                "opus".to_string(),
                "--dangerously-skip-permissions".to_string(),
                "--print".to_string(),
                "--resume".to_string(),
                "S".to_string(),
                "P".to_string(),
            ]
        );
    }

    /// A grok default resumes with grok's own flag grammar — no claude
    /// flags (`--print`/`--dangerously-skip-permissions`) invented; the
    /// prompt is PTY-written post-spawn.
    #[test]
    fn plan_resume_fire_grok_uses_adapter_grammar_no_claude_flags() {
        let r = resolved_cmd("grok", &["--always-approve"]);
        let (args, delivery) =
            plan_resume_fire(&r, "GROK-SID", "WAKE").expect("grok has an adapter");
        assert_eq!(
            args,
            vec![
                "--always-approve".to_string(),
                "--resume".to_string(),
                "GROK-SID".to_string(),
            ]
        );
        assert_eq!(delivery, ResumePromptDelivery::PtyWrite("WAKE".to_string()));
    }

    /// Codex resumes subcommand-style, keeping Settings → LLMs flags
    /// in front of `resume <id>`.
    #[test]
    fn plan_resume_fire_codex_is_subcommand_style() {
        let r = resolved_cmd("codex", &["--yolo"]);
        let (args, delivery) = plan_resume_fire(&r, "CDX", "WAKE").unwrap();
        assert_eq!(
            args,
            vec!["--yolo".to_string(), "resume".to_string(), "CDX".to_string()]
        );
        assert_eq!(delivery, ResumePromptDelivery::PtyWrite("WAKE".to_string()));
    }

    /// Unknown providers (custom commands) can't resume — the caller
    /// must degrade to a fresh fire (Slice-2 gate parity). Stale-assert
    /// note: hermes moved OUT of this bucket when Slice 6 gave it a
    /// ProviderResume adapter (`hermes --resume <id>`), so it now plans
    /// a resume like the rest of the Big 7.
    #[test]
    fn plan_resume_fire_unknown_provider_returns_none() {
        assert!(plan_resume_fire(&resolved_cmd("aider", &[]), "S", "P").is_none());
        assert!(plan_resume_fire(&resolved_cmd("my-agent", &["--x"]), "S", "P").is_none());
    }

    /// Hermes gained an adapter in Slice 6: flag-style resume, preset
    /// args kept.
    #[test]
    fn plan_resume_fire_hermes_is_flag_style() {
        let (args, delivery) =
            plan_resume_fire(&resolved_cmd("hermes", &[]), "HRM-SID", "WAKE")
                .expect("hermes has an adapter since Slice 6");
        assert_eq!(args, vec!["--resume".to_string(), "HRM-SID".to_string()]);
        assert_eq!(delivery, ResumePromptDelivery::PtyWrite("WAKE".to_string()));
    }

    // ── resolve_session_provider_command — 0073 override policy ──────

    /// No override (NULL/empty session_provider) = the pre-0073
    /// behavior, byte-identical: the workspace default resolution.
    #[test]
    fn session_provider_none_or_empty_keeps_the_default_resolution() {
        let default = resolved_cmd("claude", &["--dangerously-skip-permissions"]);
        assert_eq!(resolve_session_provider_command(None, &default), default);
        assert_eq!(resolve_session_provider_command(Some(""), &default), default);
    }

    /// Override matching the default agent's own provider keeps the
    /// full default resolution — preset args survive.
    #[test]
    fn session_provider_matching_default_keeps_preset_args() {
        let default = resolved_cmd("grok", &["--always-approve"]);
        let r = resolve_session_provider_command(Some("grok"), &default);
        assert_eq!(r, default, "same-provider override must keep the preset");
        // Path-qualified default binary still matches by basename.
        let default = resolved_cmd("/usr/local/bin/claude", &["--model", "opus"]);
        assert_eq!(
            resolve_session_provider_command(Some("claude"), &default),
            default
        );
    }

    /// Override differing from the default agent resolves the
    /// OVERRIDE provider's bare binary (adapter-table command).
    #[test]
    fn session_provider_override_picks_the_override_providers_binary() {
        let default = resolved_cmd("claude", &["--dangerously-skip-permissions"]);
        let r = resolve_session_provider_command(Some("grok"), &default);
        assert_eq!(r.command, "grok");
        assert!(r.args.is_empty(), "no preset args cross a provider boundary");
        // cursor's binary differs from its provider key.
        let r = resolve_session_provider_command(Some("cursor"), &default);
        assert_eq!(r.command, "cursor-agent");
    }

    /// A claude-session override on a non-claude default regains the
    /// full claude resume grammar through plan_resume_fire.
    #[test]
    fn session_provider_claude_override_plans_claude_resume_grammar() {
        let default = resolved_cmd("grok", &["--always-approve"]);
        let r = resolve_session_provider_command(Some("claude"), &default);
        assert!(r.is_claude());
        let (args, delivery) =
            plan_resume_fire(&r, "SID-73", "WAKE").expect("claude always plans");
        assert_eq!(
            args,
            vec![
                "--dangerously-skip-permissions".to_string(),
                "--print".to_string(),
                "--resume".to_string(),
                "SID-73".to_string(),
                "WAKE".to_string(),
            ]
        );
        assert_eq!(delivery, ResumePromptDelivery::PositionalArg);
    }

    /// A grok-session override on a claude default plans grok's own
    /// resume grammar — no claude flags invented.
    #[test]
    fn session_provider_grok_override_plans_grok_resume_grammar() {
        let default = resolved_cmd("claude", &["--dangerously-skip-permissions"]);
        let r = resolve_session_provider_command(Some("grok"), &default);
        let (args, delivery) =
            plan_resume_fire(&r, "GSID", "WAKE").expect("grok has an adapter");
        assert_eq!(args, vec!["--resume".to_string(), "GSID".to_string()]);
        assert_eq!(delivery, ResumePromptDelivery::PtyWrite("WAKE".to_string()));
    }

    /// Unknown override provider (rows are data) degrades to the
    /// default resolution — the on-disk probe already returned false
    /// for it, so the planner self-heals to a fresh fire.
    #[test]
    fn session_provider_unknown_override_falls_back_to_default() {
        let default = resolved_cmd("claude", &["--dangerously-skip-permissions"]);
        assert_eq!(
            resolve_session_provider_command(Some("aider"), &default),
            default
        );
    }
}

#[cfg(test)]
mod emit_path_tests {
    /// H2 — a later inject must carry the project path. An empty
    /// workspacePath is dropped by event_matches_workspace.
    #[test]
    fn inject_emits_project_path() {
        let src = include_str!("heartbeat_launch.rs");
        assert!(
            src.contains("emit_heartbeat_live(project_path, project_id, &hb.name, true)"),
            "inject must emit heartbeat_state_changed with the project path"
        );
        assert!(
            !src.contains("emit_heartbeat_live(\"\""),
            "empty workspacePath is dropped by event_matches_workspace"
        );
    }
}

#[cfg(test)]
#[path = "heartbeat_restart_tests.rs"]
mod restart_tests;

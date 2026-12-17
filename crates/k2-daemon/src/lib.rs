//! The k2-daemon library: the whole daemon.
//!
//! `src/main.rs` is a two-line shim that calls [`daemon_main::run`]. Since
//! 0.45.1 there is ONE module graph (it used to be compiled twice: privately
//! by `main.rs` and publicly here), so every static exists once and every
//! unit test runs once. Integration tests in `tests/*.rs` reach modules
//! through this library, and [`test_harness`] runs the real dispatcher
//! in-process.

// ── Full module tree (mirrors `main.rs`'s private `mod` graph) ──────
// Declared `pub` so the route dispatcher's `crate::*` references all
// resolve when `routes` is compiled into the lib for the #630 harness.
pub mod action_card_echo;
pub mod action_cards;
pub mod active_reaper;
pub mod session_reaper;
// `k2 agent harness`: move a workspace's pinned chat to another harness (0.46.6).
pub mod agent_harness;
// Who may change focus groups: a person, or an agent's permission card (0.46.17).
pub mod focus_group_routes;
pub mod chat_refresh;
pub mod agents_routes;
pub mod agent_name_repair_migrate;
pub mod agent_retire;
pub mod awareness_ws;
pub mod board_core;
pub mod board_file;
pub mod board_routes;
pub mod boot_phases;
pub mod boot_status;
/// `k2 capabilities` (prd-tauri-core-0467-v1 TC-17).
pub mod capabilities;
/// `GET /cli/kit/explain`: `k2 explain <kit id>`, the Markdown kit's page.
pub mod kit_explain_route;
pub mod ptyd_status;
pub mod ptyd_adopt;
pub mod daemon_stop;
pub mod keep_alive;
/// The K5 bridge's stop at boot: this computer runs K5 now.
pub mod k5_home;
/// K5's daemon's part in the takeover (the engine's go, the commit, the
/// home move's undo). Brand k5 only.
#[cfg(all(unix, k2_bridge_receive))]
pub mod k5_takeover;
/// The K2 side of the handover to K5 (arm, serve, retire, the first check).
#[cfg(k2_bridge_serve)]
pub mod k5_handover;
/// K5's side after its commit: stored, the vault's re-key, K2's retires.
#[cfg(all(k2_bridge_receive, target_os = "macos"))]
pub mod k5_after_commit;
/// The move lock at boot: no daemon starts on a half-moved home.
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
pub mod boot_move_lock;
pub mod session_liveness;
pub mod browser_routes;
pub mod canonical_session;
pub mod chat_routes;
pub mod sandbox_chat_routes;
pub mod sandbox_reaper;
pub mod v1_ws_message;
pub mod v1_ws_postal;
pub mod msg_log;
pub mod msg_verify;
pub mod postal_net;
pub mod postal_routes;
pub mod claude_auth_host;
pub mod subscription_usage;
pub mod usage_switch;
pub mod classify_routes;
pub mod cli;
pub mod cli_response;
pub mod clone_routes;
pub mod clone_vault;
pub mod clone_gate;
pub mod clone_preview;
pub mod clone_proposal_routes;
pub mod thread_transfer_routes;
pub mod companion_routes;
pub mod connect_users_routes;
/// Two-step sign-in for Connect logins (0.47.2 M1, dark).
pub mod connect_mfa;
/// The root owner reset's socket (0.46.20, root helper protocol 24).
#[cfg(unix)]
pub mod owner_reset_door;
/// Password reset links for logins (0.46.20).
pub mod login_reset_routes;
/// The notice a password reset leaves its login, app and phone (0.46.20).
pub mod reset_notice;
// 0.46.20: "Let other brands' apps sign in" (boot-status signIn, login gate).
pub mod cross_brand_clients;
// phone-web-off (2026-10-24): Companion pairing codes + device sessions.
pub mod connect_device_routes;
// phone-web-off: the /pair landing page + the iOS app-site-association file.
pub mod pair_page;
pub mod login_throttle;
/// The sign-in lockout's daemon half: known-device cookie, locked answer (0.46.20).
pub mod signin_lock;
pub mod db_routes;
pub mod events;
pub mod federation_address;
pub mod federation_drain;
// 0.47.1: the outbox's give-way rule, sender notes and owner surface.
pub mod federation_outbox;
pub mod federation_peer_revoke;
// 0.46.19: a workspace's new handle / display name, told to paired peers.
pub mod federation_rename;
// 0.46.18: brief retries for a federated send's roster and POST dials.
pub mod federation_retry;
// Sew S27 grant hook: thin mgmt UDS client + the outbox delivery worker.
pub mod sew_mgmt;
pub mod tool_hook_worker;
// Voice rooms (preview): the K2 Admin Space's facts, grants and the fixed
// default Space, before each grant-hook sweep plans it.
pub mod voice_admin;
// Voice rooms (preview), lane C: the voice BFF, occupancy feed, moderation
// and `/cli/voice/*`.
pub mod voice;
// People and channels on Home (prd-home-people-channels-v1 S2/S3): held
// person sessions, the Sew gateway follower and `/cli/home-chat/*`.
pub mod home_chat;
pub mod feedback_routes;
pub mod federation_rosters;
pub mod federation_routes;
pub mod federation_vault;
pub mod fs_routes;
/// Where a Member's files reach (0.46.20): the `/cli/fs/*` gate for
/// Member and Voice & Chat logins.
pub mod fs_scope;
/// Live docs (Markdown multiplayer v1): the vendored multiplayer kit's
/// sessions, K2 as its host, `/cli/docs/*`.
pub mod docs;
pub(crate) mod docs_host;
/// prd-app-caps-0464-v1 AC16/AC17 (0.46.4): `files.downloads` / `files.download`.
pub mod fs_download;
/// Resumable transfers (0.46.9): the pass side (`/cli/fs/upload/*`, the
/// download tokens) and the token door (`/_k2/transfers/`).
pub mod transfer_routes;
pub mod transfer_door;
pub mod fs_live;
pub mod charter_compose_watch;
/// The home database switch, daemon side (prd-k2-db-rename-v1): the
/// refusal card, `GET /cli/db-home`, `POST /cli/db-home/keep`.
pub mod db_home_routes;
/// Folder-trust gate, daemon side (security sweep SS9–SS11): the card,
/// the spawn gate, the 409, `/cli/folder-trust/*`, boot.
pub mod folder_trust;
/// Plan 4b v6: accept Claude's bypass-permissions question for one
/// workspace (Workspace settings → Agent, the Kessel sheet).
pub mod bypass_consent_routes;
/// Re-scan folders with live K2 sessions when their risky files change
/// (U0: Claude reloads hooks mid-session).
pub mod folder_trust_watch;
/// The one-time close of duplicate owner notices (0.47.2).
pub mod notice_dedup;
pub mod notify_bound;
// Zen Mode v1 (prd-zen-mode-v1 S1): `/cli/zen/*` + the `~/.k2/zen` watcher.
pub mod zen_lib_bundled;
pub mod zen_lib_routes;
pub mod zen_downloads_routes;
pub mod zen_links_routes;
pub mod zen_remote_routes;
pub mod zen_routes;
pub mod zen_sync_routes;
pub mod zen_watch;
pub mod grid_emitter;
pub mod git_routes;
/// First run without git (0.46.4): `/cli/git-tools*` + the headless watch loop.
pub mod git_tools_routes;
/// Changes tab v1.1 (C5): review notes routes (store in k2_core::git_notes).
pub mod git_notes_routes;
/// Changes tab v1: debounced `git_changed` events (watcher + git routes).
pub mod git_live;
pub mod heartbeat_app_routes;
// 0.45.5 app identity surface: `/cli/agent/identity` + `/cli/agent/handle`.
pub mod agent_identity_routes;
pub mod heartbeat_launch;
// 0.46.9: is a heartbeat's session still good to wake (limit, sign-in, token).
pub mod hb_stale;
pub mod agent_wake;
pub mod heartbeat_monitor;
// The Org Chart (prd-org-chart-v1, 0.46.11): `/cli/organization/*`, the
// night pass, the feed field and reach. Store + rules: k2_core::org_chart.
pub mod org_chart;
pub mod acting_as;
// 0.47.1 (session-end-reason-v1): an ended session's refusal says why.
pub mod session_end_stamp;
pub mod connection_note;
// 0.46.11: one server-wide queue for scheduled LLM wakes, sized from the
// machine (the Org Chart's night run and ask fan-out first).
pub mod wake_governor;
// 0.46.6: pause / resume another workspace's heartbeat (people; agents ask).
pub mod heartbeat_other;
// 0.46.17: a heartbeat turned off, or paused on the LLM usage limit, says so.
pub mod heartbeat_turned_off;
pub mod heartbeat_routes;
// 0.46.19: wake-when heartbeats, a heartbeat plus its check job (prd-heartbeat-when-v1).
pub mod heartbeat_when;
// `k2 job`: daemon-run scheduled jobs (prd-vault-gaps-v1 item 5).
pub mod jobs;
pub mod hire_routes;
// 0.47.1: what "Let this agent hire agents" covers after the hire: placing
// an agent it hired (focus group, Home group, connections).
pub mod hire_placement;
pub(crate) mod template_routes;
pub(crate) mod template_hello;
pub mod heartbeat_wait;
pub mod home_avatar_routes;
// Desktop mirrors (0.46.4): this computer's app forwards its former
// in-process k2-core commands here; owner token only.
pub mod desktop_mirror_routes;
// Remote desktop (prd-remote-desktop-tab-v1 D2, 0.46.11): `/cli/desktop/*`.
pub mod desktop;
pub mod desktop_host;
// Local Grok Bots (0.45.7): `/cli/grokbots/*` + the change poller.
pub mod grokbots_routes;
pub mod grokbots_watch;
pub mod power;
pub mod inbox_routes;
pub mod wiki_routes;
// K2 Mail foundation (prd-email-server-v1) — Stalwart-sidecar mail
// family: supervisor/jmap/doctor skeletons + per-concern `/cli/mail/*`
// handlers, dispatched by the thin `mail_routes` shim. Linux-only at
// RUNTIME (supervisor::mail_supported); compiles + tests everywhere.
pub mod mail;
pub mod mail_routes;
pub mod root_helper;
pub mod root_helper_routes;
// Workspace data sidecar (prd-workspace-data-sidecar-v1) — supervised
// Postgres + JSONB store. Linux-only at RUNTIME (`sql_supported`).
// A K2-run Postgres older than its installed package (health loop).
pub mod pg_stale;
pub mod sew;
pub mod sql;
pub mod sql_routes;
// K2's own `_k2_*` tables keep K2's grants only (0.46.17).
pub(crate) mod sql_k2_tables;
// Rights an older K2 left on `public` for workspaces no longer granted (0.46.17).
pub(crate) mod sql_stale_sweep;
// `k2 db browse` / `k2 db request-read`: another workspace's database, read-only, on a card (0.46.17).
pub mod db_read_routes;
pub mod v1_db;
// DNS K1 — control-plane proxy + principal-bound `/cli/dns/*` routes
// (local capability envelope + tunnel-token proxy to k2-dev-web).
pub mod dns;
pub mod dns_routes;
// Custom-domain inventory + certs (prd-custom-domains-and-certs-v1).
pub mod domains;
pub mod domain_routes;
pub mod connect_proxy;
pub mod misc_routes;
pub mod token_usage_scan;
pub mod usage_routes;
/// Usage v2 limits: live feeds (statusLine, Codex session logs) and the every-login document.
pub mod usage_live;
pub mod usage_refresh;
pub mod usage_store;
pub mod ops_routes;
pub mod ops_stream_ws;
pub mod pending_live;
// D1: the routes an agent's passport may use over TCP, kept to its own workspace.
pub mod passport_routes;
// An agent's own workspace basics.
pub mod own_workspace_routes;
// Who chose how a workspace's agent runs (Steward M1, 2026-12-04).
pub mod agent_runtime_choice;
// 0.47.2: the "Let agent" routes of the cannot-be-requested audit (server
// reads a Member reads, harmless refreshes, narrowed lists).
pub mod agent_allow;
// Permission cards (prd-agent-settings-cards-v1, 0.46.3 Beta): P0 stubs per
// lane; nothing is wired, so with the switches off K2 is unchanged.
mod permission;
// Signed approvals S1 (prd-signed-approvals-v1): `/cli/approve/*`, the
// approval card, its push and expiry.
mod approve;
// The Agent tab's switches from every door and ON from a paired phone by a
// signed approval (agent-access-write-v1, agent-access-signed-on-v1).
mod agent_access;
pub mod pinned_chat;
pub mod pinned_chat_choice;
// S1 (presence/multiplayer arc): process-wide connected-users registry +
// roster broadcast. Registered from the `/cli/sessions/events` WS handler.
pub mod presence;
pub mod access_live;
// A Connect login hears its own `access_changed` on `/cli/sessions/events`.
pub mod login_access_live;
pub mod socket_access;
// Send feedback to K2 (prd-k2-product-feedback-v1, 0.46.11): the outbox
// drain and `/cli/product-feedback/*`. Not the tickets.
pub mod product_feedback_diag;
pub mod product_feedback_drain;
pub mod product_feedback_replies;
pub mod product_feedback_routes;
pub mod project_config_routes;
pub mod project_group_member_view_routes;
pub mod project_group_routes;
pub mod project_icons;
pub mod providers;
// AR6: one owner per nested URL label (claim/point/run/transfer rule).
pub mod label_owner;
// 0.46.7: `k2 publish run --dev`: flags, caps, bind check, idle clock.
pub mod publish_dev;
// 0.46.18: where a --cmd service may listen (HOST/PORT, `k2 publish expose`).
pub mod publish_expose;
// 0.46.7: K2's own cards for who may open a site.
pub(crate) mod publish_cards;
// Multi-zone A8: the owner's card when the provider released the names.
pub(crate) mod names_release_card;
pub mod publish_routes;
// 0.46.7: `/cli/publish/visibility|open|sessions`.
pub(crate) mod publish_site_routes;
pub mod publish_runtime;
// Companion C4 (prd-companion-v2 §4) — `/cli/push/*` device
// registration + the mobile-push dispatch triggers (dormant until a
// gateway URL + token is configured).
pub mod push_routes;
// Thread push prefs routes (prd-thread-push-notifications-v1 S2).
pub mod notify_routes;
/// 0.46.8: `/cli/people/picture*`, profile pictures for K2's own people.
pub mod people_picture_routes;
/// homes-sync-v1 (0.46.1): `/cli/me/homes*`, a person's Homes between devices.
pub mod homes_routes;
/// stash-sync-v1 (0.46.7): `/cli/me/stash*`, a person's prompt stash between devices.
pub mod stash_routes;
/// The setup checklist (prd-setup-checklist-v1 C1): `/cli/first-run/*`.
pub mod first_run_routes;
/// Kessel at first run: granting the Kessel and Chief of Staff starter sets.
pub(crate) mod first_run_grants;
/// prd-agent-templates-v1 T3: the permissions step of a template hire.
pub(crate) mod hire_permissions;
/// post-idempotency-v1 (0.46.8): `clientMsgId` on Thread and project chat posts.
pub mod client_msg_id;
/// Client labels on `/cli/sessions/v2/spawn`: a phone's `"1"` is a sidecar.
pub mod client_label;
/// Idempotent sends (0.46.15): `idempotency_key` on `k2 msg`, tray
/// deliveries, `k2 thread ask` and federated sends; a repeat answers the first.
pub mod send_once;
/// Send-delay fix 2 (0.46.8): Thread and project chat posts answer before
/// the agent inject, which runs on a per-agent, in-order delivery lane.
pub(crate) mod delivery_queue;
/// 0.46.9: the delivery lanes' journal (migration 0267): a queued Thread or
/// project chat delivery survives a daemon restart.
pub(crate) mod delivery_journal;
/// 0.46.9: the Thread take check: a delivered line the agent never read in
/// is typed in once more, then the Thread is told.
pub(crate) mod delivery_take;
/// 0.47.5: is a permission prompt or a question open on a session's screen?
pub mod prompt_gate;
/// 0.47.5: messages that wait for that prompt to be answered.
pub(crate) mod held_messages;
#[cfg(all(test, unix))]
pub(crate) mod held_messages_tests;
// Thread push trigger + per-(Thread, person) coalescer (S3).
pub mod thread_push;
// Threads refuse calls (a full disk, a damaged store): status and the owner's notice.
pub mod thread_store_watch;
// push-content-available-v1 (0.46.7): stale hints for Thread changes that never alert.
pub mod stale_hint;
pub mod thread_attachments;
pub mod ticket_attachments;
// ticket-thread-v1 (0.46.17): one message on a ticket, from the ticket
// route or a Thread post to `ticket:<id>`, under every ticket rule.
pub(crate) mod ticket_comment;
// project-chat-thread-v1: files on project lines, kept in the point of
// contact's workspace.
pub(crate) mod project_chat_files;
pub mod guest_paths;
// `viewing` frames from the overlay WS: who looks at which Thread (S4).
pub mod thread_viewers;
// thread-typing-v1 (0.46.15): `typing` frames on the overlay WS, who is typing.
pub mod thread_typing;
// thread-read-v1 (0.46.1): unread/mute routes, live read frames, and the
// silent badge-correction push.
pub mod read_routes;
pub mod read_live;
pub mod badge_push;
pub mod review_checklist_routes;
pub mod routes;
// K2 Cloud S2 — boot-time consume-once ~/.k2/seed-users.json. Exposed
// in the lib so the provision_users integration suite can drive the
// SAME module function main.rs's boot sequence calls.
pub mod seed_users;
// 0.46.18: a server's first owner login, claimed from the k2.dev dashboard.
pub mod first_owner_claim;
// COMPAT-58 (#58 Phase 1 / PR-A): scoped per-session hook tokens + per-cell UDS
// (default ON; opt out with K2_HOOK_SCOPED=0). Owner never enters agent env.
pub mod cell_identity;
pub mod cell_server;
// Agent Isolation M1: per-agent cgroup identity, the passport checks on the
// session socket and TCP, whois, and the per-agent folder fence switch.
// The K5 Admin Agent (prd-k5-admin-agent-v3): switched off in this build.
pub mod admin_agent;
pub mod agent_isolation;
// Agent Isolation M2 B4: the owner's switch for root-owned agent scopes
// (`k2 agent isolation layout on|off|status`).
pub mod agent_isolation_kernel;
pub mod agent_isolation_layout;
// 0.47.1 agent sudo: an agent's `sudo` (`/cli/sudo/*`) and the server
// login (`/cli/server-login/*`).
pub mod agent_sudo;
pub mod server_login_routes;
// SOC 2 report card B-7: POST /cli/agent-principal/set.
pub mod agent_principal;
// SOC 2 report card B-4: the `/cli/compliance/*` routes, the role filter,
// the Owner's setting and the purge; the engine and scheduler at boot.
pub mod compliance_routes;
// … and what its collectors read from this daemon, in-process (the vault's
// metadata and snapshot chain check, /boot-status, the update cache).
pub mod compliance_reads;
// … the daemon unit's delegation and the bus policy (kernel rows 1c, 2, P4).
pub mod agent_isolation_delegation;
// … the agents table, stage 1 (log-only): `agents nft` (root helper protocol 20).
pub mod agent_isolation_nft;
// 0.47.1 walls: record mode (every agent session scoped; what the walls
// would refuse is counted, nothing refused).
pub mod agent_walls_record;
// … W-B3 (0.47.1): owner-token use from agent sessions, recorded, never refused.
pub mod agent_walls_owner_token;
// A /cli/* request over 5 s (or still running at 30 s) logs one line.
pub mod slow_request;
// gzip for JSON that leaves this machine; ETag/304 on the projects list.
pub mod response_wire;
// The k5 CLI's usage counters (X-K5-* headers, migration 0308).
pub mod cli_usage;
pub mod spawn_steps;
/// Plan 4b v6: a Claude started with the bypass pair that stops at start
/// is told on its Thread.
pub mod start_exit_notice;
pub mod role_launch;
pub mod secret_env_gate;
pub mod start_env;
pub mod start_record;
// The daemon's own stdout/stderr log files rotate at 50 MB (3 kept).
pub mod stderr_log;
pub mod cell_uds;
// P4-H5 (sandbox hardening): host nft fail-closed egress allowlist for microVM
// cells (default-DROP `skuid k2cell` + only 443/53). Reached ONLY from the
// microVM spawn path (linux + sandbox-microvm + K2_SANDBOX); no-op otherwise.
pub mod cell_egress;
// P4-H6 (sandbox hardening): per-session worker-uid allocator over a reserved
// high uid range. Each microVM cell's VMM drops to a DISTINCT uid → true
// multi-tenant fs isolation + per-session egress. Reached ONLY from the microVM
// spawn path (linux + sandbox-microvm + K2_SANDBOX); inert otherwise.
pub mod cell_uid_pool;
// The microVM worker's bind sources: opened from `/` with no link at any
// part. The worker binary includes this file; its tests run here.
#[cfg(target_os = "linux")]
pub mod held_dir;
// The microVM worker's launch checks (its caller, its request, the cell uid
// lease). The worker binary includes this file; its tests run here.
#[cfg(target_os = "linux")]
pub mod vmm_launch;
pub mod session_token;
// 0.46.18: how K2 started a session (a person's shell tab or an agent's).
pub mod session_origin;
#[cfg(test)]
mod shell_floor_e2e_tests;
pub mod session_fence;
/// Voice & Chat only shares (`/cli/shared*`, prd-voice-chat-only-members-v1).
pub mod shared_routes;
// Shared caller identity (Who) and workspace lookup helpers (G0).
pub mod caller_who;
// Wave 0: caller-asserted workspace must never be identity (mail/DNS grants).
pub mod caller_workspace;
// C2 (0.40.45): connection-required local agent msg/read/inbox.
pub mod comms;
// P3b (sandbox / K2-as-a-server): per-session stream tokens + the public
// `POST /v1/sandboxes` route + policy-resolver. Behind K2_SANDBOX_API (OFF).
pub mod stream_token;
// P4-H4 (sandbox hardening): per-principal + global concurrent-cell cap (429).
// Reached ONLY via /v1/sandboxes (K2_SANDBOX_API, default OFF).
pub mod sandbox_quota;
// Durable host-session spawn queue (prd-host-session-spawn-queue-v1).
pub mod spawn_queue;
pub mod v1_sandboxes;
// F1 (prd-v1-api-completion §3): NON-SANDBOXED host sessions on /v1 —
// spawn/list/message/read a real session in a granted workspace, no microVM.
// Behind the /v1 surface gate (K2_API, default OFF); honestly labeled
// `"sandbox":"none"`.
pub mod v1_host_sessions;
// Julie 2–4: POST /v1/w hire + wiki notes + context layers (host-sessions cap).
pub mod v1_hire;
pub mod v1_capabilities;
// Sew S28 / K6: chat-pass keyring (vault), /v1/chat/jwks, rotation tick.
pub mod chat_pass;
// Shared ES256 helpers (capability key + chat-pass keys).
pub mod es256;
// The type check every JWT verifier runs on exp/nbf/iat.
pub mod jwt_time_claims;
// F2 (sandbox): per-session agent response log + principal→session ownership map
// backing GET /v1/sandboxes/<id>/messages. Reached ONLY via the K2_SANDBOX_API
// surface (default OFF) + the scoped /cli/respond cell verb.
pub mod sandbox_responses;
pub mod session_activity;
// prd-daemon-activity-and-thread-working-v1 S1: `POST /hook/event` ingest +
// owner check, and the daemon-owned hook installer.
pub mod hook_ingest;
pub mod activity_store;
pub mod activity_transcript;
pub mod agy_pairing;
// prd-daemon-activity-and-thread-working-v1 S4: activity_changed + snapshot.
pub mod activity_events;
pub mod activity_routes;
// S6: the Thread working strip (turns, ephemeral `activity` frames).
pub mod thread_activity;
/// workbench-v1 B7: K2's changed-files card per turn on a worktree agent's Thread.
pub mod turn_changes;
/// N1 (prd-app-caps-0464-v1 AC29, 0.46.4): the catch-up GET's per-caller limit.
pub mod thread_activity_limit;
pub mod hook_install;
pub mod session_events;
pub mod session_events_ws;
// inbox-stream-v1 (0.46.7): the phone inbox stream on /cli/sessions/events.
pub mod inbox_stream;
// hub-viewing-v1 (0.46.8): `viewing` on /cli/sessions/events.
pub mod hub_viewing;
pub mod session_author;
// thread-mine-v1 (0.46.8): `mine` on a person's Thread docs, per reader.
pub mod thread_mine;
pub mod session_lookup;
// 0.46.13: `/cli/sessions/model`: switch one session's model live, the
// CLI's saved default put back.
pub mod session_model;
pub mod sessions_bytes_ws;
pub mod sessions_grid_ws;
pub mod sessions_ws;
pub mod settings_routes;
// New k5 command (Beta): the owner's switch, `/cli/k5-cli`.
pub mod cli_beta_routes;
pub mod sidecar_routes;
/// Workbench W1 (0.46.7): worktree sidecars (review, interrupt, land, retire).
pub mod sidecar_worktree;
// prd-workspace-sessions-cli-v1 (0.46.7): one runner per conversation (the
// shared seam), the one workspace session list, and the `k2 sessions` routes.
pub mod conversation_owner;
pub mod workspace_roster;
pub mod workspace_sessions_routes;
pub mod ticket_settings_routes;
// K2 compute nodes (prd-k2-compute-nodes-v1): routes + the live engine.
pub mod compute_admin;
pub mod compute_share;
pub mod compute_trust;
pub mod compute_advertise;
// A workspace's compute node list (0.46.8): `k2 compute allow-nodes`.
pub mod compute_allow;
// `--cache-required`: a job pinned to the node that holds its cache.
pub mod compute_cache_pin;
// A compute job's GPU ask (0.46.11): parse, placement skip, refusals.
pub mod compute_gpu_ask;
// A compute job's own --network ask (0.46.14): parse, placement, refusals.
pub mod compute_job_network;
// A compute job's --userns ask (0.46.18): parse, placement, refusals.
pub mod compute_userns_ask;
// A compute job's --cold-slot ask (protocol 12): parse, placement, refusals.
pub mod compute_cold_slot;
// Git access for compute jobs (0.46.9, GH#78): `k2 compute git-access`.
pub mod compute_git;
// `k2 ci` (0.46.10, C6a): CI on compute: the routes and the watch loop.
pub mod ci_engine;
pub mod ci_release;
pub mod ci_routes;
pub mod compute_rollout;
pub mod compute_rollout_stagger;
// The Compute Garden's node load tile (`compute.nodes`, catalog v49).
pub mod compute_garden;
pub mod compute_local;
// Auto jobs held on this server until a node that fits has a free slot
// (0.46.17): the hold, its words, and the dispatch order.
pub mod compute_hold;
// A CI job may end our own Standard runs on the node it needs (0.46.18).
pub mod compute_displace;
// Is a release running? One guard for the fleet (prd-compute-care-0476 6a).
pub mod compute_release_guard;
// One reboot card for every node that needs a reboot, never during a release (6a).
pub mod compute_reboot_card;
// "Allow managing compute nodes" (`compute_manage`, 0194).
pub mod compute_manage;
// `k2 compute move` and `--avoid` (0.46.8): queued jobs to auto or a node.
pub mod compute_move;
// What this server lets a node take: its pause and pinned-only handlers.
pub mod compute_node_flags;
// `k2 compute node remove` and its card's Allow (0.46.20).
pub mod compute_node_remove;
// Compute join links (prd-compute-join-links-v1, 0.47.1).
pub mod compute_join_links;
pub mod compute_node_labels;
// Package requests through nodes (0.46.9, self-serve environments).
pub mod compute_pkg;
pub mod compute_place;
// The compute store's retention, `k2 compute prune`, pin/unpin (0.46.17).
pub mod compute_retention;
/// B2: cache generations on the controller (plan fields, scratch refs, lineages).
pub mod compute_gens;
// `k2 compute rightsize` and `--mem auto` (prd-compute-blacksmith-class-v1 R1).
pub mod compute_rightsize;
// `k2 compute logs --search` (prd-compute-blacksmith-class-v1 O1).
pub mod compute_logsearch;
// `k2 compute stats` (prd-compute-blacksmith-class-v1 O2).
pub mod compute_jobstats;
// Receipts and build statements (prd-compute-build-attestations-v1 S3).
pub mod compute_provenance;
// `.k2/compute.toml` defaults and presets (prd-compute-easy-mode-0467 CE-3).
pub mod compute_preset;
pub mod compute_secrets;
pub mod compute_routes;
// D1: a fenced agent's job ships no source yet.
pub mod compute_fenced;
// A job's earlier attempts: their list, `logs --attempt N`, `fetch --attempt N`.
pub mod compute_attempts;
// Which repo a run ships when the caller's folder decides it (repoDir).
pub mod compute_repo_pick;
// The job and node views (`nodes`, `status`, `queue`, `jobs`, `get`, `cancel`).
pub mod compute_views;
/// A pinned job that waited long gets one note (0.46.17).
pub mod compute_pinned_wait;
/// `k2 compute run --strict`: bash -euo pipefail (0.46.17).
pub mod compute_strict;
/// App runtime stage 1 (prd-k2-app-runtime-v1): `/cli/app/*` routes.
pub mod apps;
pub mod compute_shards;
// iPhone on a Mac compute node (0.46.7): the `ios-node` lane's daemon half.
// Unix only, like the lane (IR-12); other OSes get no-op hooks.
#[cfg(unix)]
pub mod compute_sim;
#[cfg(not(unix))]
pub mod compute_sim {
    pub const SIM_STREAM_PATH: &str = k2_core::compute::proto::sim::STREAM_PATH;
    pub fn install() {}
    pub fn on_sim_state(_: &str, _: &k2_core::compute::proto::sim::SimStateFrame) {}
    pub fn on_offer(_: &str, _: Option<&k2_core::compute::proto::sim::SimFacts>) {}
    pub fn sync_frame(_: &str, _: u32) -> Option<k2_core::compute::proto::frames::Frame> {
        None
    }
    pub async fn serve_sim_stream(_: &mut tokio::net::TcpStream) {}
}
pub mod compute_tenant_guard;
pub mod compute_stall;
pub mod compute_ws;
pub mod compute_ws_ends;
// K2 vault (prd-k2-vault-v1): daemon glue + `/cli/vault/*`.
pub mod vault;
pub mod vault_handoff_routes;
pub mod vault_routes;
pub mod vault_sshkey_routes;
pub mod vault_use_routes;
pub mod vault_run_routes;
pub mod vault_systemd_routes;
// Box moves carry the vault (prd-box-move-carry-v1): `/cli/migrate/secrets/*`.
pub mod migrate_secrets_routes;
// Garden v3 data sources (prd-garden-v3-external-data-cards-v1): the poller,
// trigger wakes, `/cli/sources/*`, and the shared sleep/wake detector.
pub mod sources;
pub mod sources_routes;
// Sew chat for agents (`k2 chat`, S30 core): `/cli/sew/chat/*`, the chat
// approval queue `/cli/sew/approvals*`, and the `SewChat` seam to Sew.
pub mod sew_chat;
pub mod wall_jump;
// Garden data (prd-gardens-local-services-v1 1A, contract-garden-data-v1):
// widget keyspaces, grants, the widget door `/cli/zen/call` and the agent
// door `/cli/zen/data/*`.
pub mod garden_data;
// Garden access (prd-garden-access-v1 A1): caller → History actor, the G8
// delete hook and the daily History sweep. The store is k2-core's.
pub mod garden_access;
// Permission cards on by default (0.46.11): the boot pass and the owner's
// one notice.
pub mod permission_default;
pub mod card_tiers;
pub mod cards_routes;
pub(crate) mod card_audit;
pub(crate) mod general_cards;
pub(crate) mod card_sample;
pub(crate) mod card_view;
pub(crate) mod card_for;
pub mod gardens_manage;
pub mod zen_agent_routes;
pub mod zen_agents_order_routes;
pub mod zen_data_routes;
// Garden access (prd-garden-access-v1): the list routes and gate (A2) and
// K2's own garden.access / garden.delete cards (A4).
pub mod zen_garden_cards;
pub mod zen_access_routes;
// 0.46.5 S0: K2's zen.sign card (a widget version whose manifest changed).
pub mod zen_sign_cards;
// Garden History (A6, G29): edits outside K2 and the History merge.
pub mod zen_history;
pub mod llm_account_for;
pub mod llm_accounts_routes;
/// Auto-rotate for LLM subscriptions (opt-in, per person): the loop.
pub mod llm_auto_next;
/// Out of usage (0.46.17): K2's notice when an agent's login runs out.
pub mod llm_out_notice;
/// Mobile dev (prd-mobile-dev-v1, 0.46.6): `/cli/sim/*`.
pub mod sim_routes;
/// Mobile dev S3: `/cli/sim/stream` (JPEG frames + people's input).
pub mod sim_stream_ws;
/// The device stream engine's hub (fix 10, S2): one capture and one encode
/// per layer per source, fanned out to viewers; the sim and desktop routes
/// sit on it.
pub mod stream;
pub mod llm_accounts_runtime;
pub mod person_wallet_routes;
pub mod person_wallet_runtime;
pub mod remote_session_routes;
pub mod remote_session_sessions;
pub mod signal_format;
pub mod skill_layers_routes;
pub mod skills_routes;
// Context management stack — optional AGENTS.md layer stack (prd-context-hamburger-v1).
pub mod context_routes;
pub mod spawn;
pub mod terminal_event_sink;
pub mod terminal_lifecycle_routes;
pub mod terminal_routes;
// 0.47.1: `k2 terminal spawn` runs its command once; one tab, in its workspace.
pub mod terminal_spawn_once;
pub mod themes_routes;
pub mod triage;
pub mod tunnel_tls_listener;
pub(crate) mod tunnel_tls_names;
pub mod tunnel_zone_certs;
pub mod tunnel_zone_renewer;
// 0.46.3: the real client IP for tunnelled Apps (PROXY v2 from frpc).
pub mod client_ip;
// 0.46.8: K2's relay addresses are never a visitor; visitor-IP status (PB-6).
pub mod relay_addrs;
// 0.46.7: the gate in front of a published site (private, PIN, public).
pub mod site_gate;
pub mod tunnel_autostart;
// GitHub #91: fetch the box's own public name; restart frpc when it's silent.
pub mod tunnel_public_probe;
pub mod tunnel_ingress_listener;
// Runtime stage H: front-door hand-off (no-downtime upgrades).
pub mod front443;
// 0.46.6: the public-ports view and the owner's firewall options.
pub mod firewall;
pub mod handoff;
pub mod handoff_setup;
pub mod tunnel_identity_routes;
pub mod upstream_dial;
// 0.46.3: tunnel splice provenance + proxy-target policy.
pub mod splice_guard;
pub mod update_routes;
// SOC 2 report card B-6: each update's signature check, kept in k2.db.
pub mod update_verifications;
// 0.47.3: the updater installs only its own brand's programs (the mark).
pub mod update_brand;
// The successor signal (K5 ships as a new app): `/cli/successor`.
pub mod successor_routes;
// A2: the Linux self-update carries the k5 program beside the daemon.
pub mod k5_cli_update;
pub mod v2_session_map;
pub mod v2_spawn;
// Re-own a cell's folder tree on resume or fork without following a link.
#[cfg(unix)]
pub mod nofollow_chown;
// K2 vault V4 (prd-k2-vault-v1 KV18, VS5/VS6): the single outbound gate and
// the fetch engine built on it.
pub mod egress;
pub mod vault_fetch;
// Link previews (prd-link-previews-v1): the guarded fetcher and its route.
pub mod link_preview;
pub mod wake_headless;
pub mod watchdog;
pub mod workspace_layouts_dedup;
mod inject_steps;
pub mod workspace_msg;
pub mod workspace_profile_route;
pub mod workspace_resources_migrate;
pub mod workspace_resources_routes;
pub mod workspace_routes;
pub mod overlay_routes;
pub mod overlay_ws;
pub mod room_stream_ws;
pub mod fs_events_ws;
pub mod activity_events_ws;
pub mod skin_hydra;
pub mod skin_role_paths_routes;
pub mod skin_routes;
// Room-scope R6: `GET /cli/skin/me` (lane 4, 0.46.1).
pub mod skin_me_routes;
pub mod app_mobile_routes;
pub mod app_profile_routes;
// Push notifications for custom Apps (prd-custom-app-push-v1, 0.46.4).
pub mod app_push;
// Phone pairing for custom Apps (prd-app-phone-pairing-v1, 0.46.5).
pub mod app_pairing;
// App account deletion (0.46.9): a person deletes their own account from
// inside an App (App Store 5.1.1(v)); `k2 app set`, `k2 app account-deletion`.
pub mod app_account_deletion;
// App client logs (0.46.9): a device's redacted crash/log bundle; `k2 app
// logs <app> --client`.
pub mod app_client_logs;
// Email Notifications (prd-email-notifications-core-v1, 0.46.5): K2's
// one-way mail from senders no agent can read, the App `email.send` door.
pub mod email_notify;
// agent-app-users (0.46.4): invites, owner reset links, App invite settings.
pub mod app_user_invites;
pub mod chat_channel_routes;
pub mod chat_map_routes;
// Sew 0.6.0: an App's own chat.channels / chat.setChannels (App-governed Spaces).
pub mod governed_app_routes;
pub mod guest_chat_routes;
pub mod guest_rooms_routes;
pub mod skin_gateway;
// K2's own static file server (0.46.7 static Apps, prd-tauri-core-0467-v1 TC-2).
pub mod static_files;
// The daemon's Tokio runtime for plain std threads (wakes off the runtime).
pub mod rt;
// The boot sequence (was the body of `main.rs`).
/// What the daemon's command line may be: one list per build, checked first.
pub mod daemon_argv;
pub mod daemon_main;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod held_names_tests;
/// A throwaway Postgres server for real-Postgres tests (compute jobs only).
#[cfg(test)]
pub(crate) mod test_pg;
#[cfg(test)]
mod codex_no_daemon_tests;
#[cfg(all(test, unix))]
mod client_label_tests;
#[cfg(all(test, unix))]
mod codex_conversation_bind_tests;
#[cfg(test)]
mod sessions_main_tests;
#[cfg(test)]
mod sdk_tarball_pin_tests;

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::broadcast;

use crate::events::{WireEvent, EVENT_CHANNEL_CAP};

/// Build/identity banner (logged at boot, served by `/ping`).
pub const BANNER: &str = concat!(
    "k2-daemon ",
    env!("CARGO_PKG_VERSION"),
    " (tokio)",
);

/// Shared per-process state pulled into every connection task. Cheap to
/// clone: all fields are either `Copy`, `&'static`, or `Arc`-wrapped.
///
#[derive(Clone)]
pub struct DaemonState {
    pub token: Arc<String>,
    pub started_at: Instant,
    pub port: u16,
    /// Broadcast channel the daemon's `AgentHookEventSink` publishes into.
    /// Every `/events` WS subscriber takes a `Receiver` off this sender.
    pub event_tx: Arc<broadcast::Sender<WireEvent>>,
    /// Supervisor-agnostic graceful-shutdown trigger (#651). Mirrors the
    /// `main.rs` field. `Some` in the running daemon; a `send(())` here
    /// drives the SAME teardown path SIGINT uses so the supervisor (launchd
    /// `KeepAlive` / systemd `Restart=always`) respawns the process. `None`
    /// in the test harness so `POST /cli/daemon/restart` can be asserted
    /// (200 + would-restart) WITHOUT firing a real restart.
    pub shutdown_tx: Option<broadcast::Sender<()>>,
    /// The login limiter (per-IP buckets + LM4 anonymous-failure
    /// ceiling) of THIS daemon. One per process in production, shared by
    /// the main and tunnel-ingress listeners; one per in-process test
    /// daemon, so tests never share limiter state.
    pub login_limiter: Arc<crate::login_throttle::LoginLimiter>,
}

// ── #630 auth-route integration harness ─────────────────────────────
//
// Compiled ONLY into the test-facing lib (never the binary). Lets
// `crates/k2-daemon/tests/auth_routes_integration.rs` spin a real
// in-process daemon listener and drive REAL HTTP requests through
// `routes::dispatcher::dispatch` so the full dispatch + auth-gate +
// handler stack is exercised end-to-end.
pub mod test_harness {
    use super::*;
    use std::net::TcpListener as StdTcpListener;
    use tokio::net::TcpListener;

    /// A running in-process daemon for tests. Holds the bound port +
    /// owner token; the accept loop runs on the ambient tokio runtime.
    pub struct TestDaemon {
        /// Owner (host) daemon token — passes `token_is_owner`.
        pub owner_token: String,
        /// The ephemeral port the listener bound.
        pub port: u16,
        /// Bound socket address (loopback or `0.0.0.0`).
        pub local_addr: std::net::SocketAddr,
        /// PRD connect-login-edge-only: a per-harness TUNNEL-INGRESS
        /// listener (`tunnel_ingress_listener::spawn`) running the same
        /// dispatcher tagged `Ingress::Tunnel`. Connect here to exercise
        /// the tunnel gate exactly as the E2E splice / frpc would.
        pub tunnel_port: u16,
        /// This daemon's own login limiter (both listeners share it).
        pub login_limiter: Arc<crate::login_throttle::LoginLimiter>,
        /// This daemon's main port in the splice guard's registry (0.46.3);
        /// unregistered when the harness is dropped.
        _daemon_port_reg: crate::splice_guard::DaemonPortReg,
    }

    /// A guest who chose `password` themselves (the person's own path,
    /// must-change off), for tests that need a guest who simply signs in.
    /// 0.46.6: a password the Owner, an Admin, an agent or K2 sets on the
    /// users routes asks for a new one at the next sign-in (a 403 with a
    /// change token, never a pass), so setup that only wants a signed-in
    /// guest uses this. Tests about that set path call the route and
    /// assert the 403. Panics on a store error.
    pub fn guest_with_own_password(username: &str, password: &str) {
        let p = k2_core::skin::set_principal_password(username, Some(password))
            .unwrap_or_else(|e| panic!("guest_with_own_password {username}: {e}"));
        assert!(!k2_core::skin::must_change::is_flagged(&p.id).expect("flag read"), "{username}: must-change stays off");
    }

    /// Bind an ephemeral `127.0.0.1:0` listener, mark boot-status
    /// `ready` (so the dispatcher's readiness gate lets real routes
    /// through), and spawn the accept loop calling the REAL
    /// [`crate::routes::dispatcher::dispatch`]. Returns the chosen port
    /// and the owner token. Must be called from within a tokio runtime
    /// (e.g. `#[tokio::test]`).
    ///
    /// The seeded connect-user store is the caller's responsibility —
    /// seed via `k2_core::connect_users::{add_user,set_role,
    /// create_session}` after pointing `$HOME` at a tempdir.
    pub async fn start(owner_token: impl Into<String>) -> TestDaemon {
        start_on(owner_token, "127.0.0.1:0").await
    }

    /// Like [`start`] but binds `addr` (e.g. `0.0.0.0:0` for LAN tests).
    /// `TestDaemon.local_addr` is the actual bound address — LAN tests
    /// must assert it is unspecified, not merely that 127.0.0.1 connects.
    pub async fn start_on(owner_token: impl Into<String>, addr: &str) -> TestDaemon {
        let owner_token = owner_token.into();
        // As at daemon boot: std-thread wakes run in this test's runtime.
        crate::rt::install(tokio::runtime::Handle::current());
        crate::docs_host::ensure_installed();
        crate::sql::init_host();
        crate::desktop_host::install();

        let std_listener = StdTcpListener::bind(addr).unwrap_or_else(|e| {
            panic!("bind {addr}: {e}");
        });
        let local_addr = std_listener.local_addr().expect("local_addr");
        let port = local_addr.port();
        crate::publish_runtime::set_loopback_port(port);
        // Windows has no per-cell socket: a K2 terminal reaches the daemon
        // only over TCP, through the K2_PORT its spawn env carries (the
        // daemon sets this at boot). Unix terminals use the cell socket.
        #[cfg(windows)]
        k2_core::hook_config::set_port(port);
        let daemon_port_reg = crate::splice_guard::register_daemon_port(port);
        k2_core::listen::set_lan_bound(local_addr.ip().is_unspecified());
        std_listener
            .set_nonblocking(true)
            .expect("set_nonblocking");
        let listener = TcpListener::from_std(std_listener).expect("tokio adopt listener");

        // The activity store consumes the hook plane in main.rs; run it
        // here too so `/hook/*` reaches rows and the compat events.
        crate::activity_store::spawn();
        crate::activity_events::spawn();
        crate::thread_activity::spawn();
        crate::turn_changes::spawn();
        crate::llm_out_notice::spawn_resume();
        crate::overlay_routes::spawn_card_expiry();
        crate::approve::expiry::spawn();
        crate::overlay_ws::install_move_listener();
        // A spawn that finishes waiting git steps emits ProjectsChanged.
        crate::git_tools_routes::install_listener();
        crate::read_routes::boot();

        // The dispatcher 503s every real route until boot-status is
        // `ready`; flip it so auth tests see real status codes.
        crate::boot_status::set_ready();

        let (event_tx, _rx) = broadcast::channel::<WireEvent>(EVENT_CHANNEL_CAP);
        let event_tx = Arc::new(event_tx);

        let state = DaemonState {
            token: Arc::new(owner_token.clone()),
            started_at: Instant::now(),
            port,
            event_tx,
            // #651: the test harness must NEVER fire a real restart. `None`
            // makes the `POST /cli/daemon/restart` handler return its 200
            // "would-restart" response and SKIP the live shutdown trigger,
            // so gate + happy-path can be asserted without killing the test
            // process.
            shutdown_tx: None,
            // Its own limiter: no other test daemon in this process can
            // trip it, and the test can drive it through `TestDaemon`.
            login_limiter: Arc::new(crate::login_throttle::LoginLimiter::new()),
        };
        let login_limiter = state.login_limiter.clone();

        // Per-harness tunnel-ingress listener with THIS state (never the
        // process-wide record — each test has its own owner token).
        let tunnel_port = crate::tunnel_ingress_listener::spawn(state.clone())
            .await
            .expect("spawn tunnel-ingress listener");
        // App gateway links (runtime S14) dispatch with this harness's state.
        crate::apps::gateway::install(state.clone());

        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, peer)) => {
                        let st = state.clone();
                        // I4: same peer classification as `main.rs`.
                        let ingress = crate::routes::dispatcher::Ingress::from_peer(peer);
                        tokio::spawn(async move {
                            crate::routes::dispatcher::dispatch(stream, st, ingress).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        });

        TestDaemon {
            owner_token,
            port,
            local_addr,
            tunnel_port,
            login_limiter,
            _daemon_port_reg: daemon_port_reg,
        }
    }
}

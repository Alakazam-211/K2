//! `/cli/mail/*` route shim — K2 Mail (prd-email-server-v1 §11).
//!
//! THIN dispatcher only: every handler lives in a per-concern file
//! under `crate::mail` so later slices (S1 supervisor, S2 domains,
//! S3 addresses, S4 read/wait, S5 send/approvals, S6 doctor) never
//! collide in one giant routes file. The path → file partition map —
//! FROZEN for later slices:
//!
//! | path                              | handler file            |
//! |-----------------------------------|-------------------------|
//! | GET  /cli/mail/status  (REAL)     | mail/routes_server.rs   |
//! | GET  /cli/mail/preflight (REAL,S1)| mail/routes_server.rs   |
//! | POST /cli/mail/server/enable      | mail/routes_server.rs   |
//! | POST /cli/mail/server/disable     | mail/routes_server.rs   |
//! | POST /cli/mail/server/rotate-admin| mail/routes_server.rs   |
//! | POST /cli/mail/server/uninstall   | mail/routes_server.rs   |
//! | POST /cli/mail/server/upgrade     | mail/routes_server.rs   |
//! | GET  /cli/mail/config             | mail/routes_server.rs   |
//! | POST /cli/mail/config/set         | mail/routes_server.rs   |
//! | POST /cli/mail/config/forward-new-per-day | mail/forward.rs |
//! | POST /cli/mail/config/forward-copies-per-day | mail/forward.rs |
//! | POST /cli/mail/config/forward-copies-per-hour | mail/forward.rs |
//! | GET  /cli/mail/doctor             | mail/routes_server.rs   |
//! | POST /cli/mail/doctor (run, S6)   | mail/routes_server.rs   |
//! | POST /cli/mail/domain/add         | mail/routes_domains.rs  |
//! | POST /cli/mail/domain/remove      | mail/routes_domains.rs  |
//! | POST /cli/mail/domain/check       | mail/routes_domains.rs  |
//! | GET  /cli/mail/domain/list        | mail/routes_domains.rs  |
//! | GET  /cli/mail/domain/show        | mail/routes_domains.rs  |
//! | POST /cli/mail/address/create     | mail/routes_addresses.rs|
//! | POST /cli/mail/address/delete     | mail/routes_addresses.rs|
//! | POST /cli/mail/address/password   | mail/routes_addresses.rs|
//! | GET  /cli/mail/address/list       | mail/routes_addresses.rs|
//! | GET  /cli/mail/messages           | mail/routes_messages.rs |
//! | GET  /cli/mail/read               | mail/routes_messages.rs |
//! | GET  /cli/mail/attachments        | mail/routes_messages.rs |
//! | GET  /cli/mail/wait               | mail/routes_messages.rs |
//! | POST /cli/mail/send               | mail/routes_send.rs     |
//! | POST /cli/mail/reply              | mail/routes_send.rs     |
//! | GET  /cli/mail/outbox             | mail/routes_send.rs     |
//! | POST /cli/mail/forward-message    | mail/routes_send.rs     |
//! | GET  /cli/mail/approvals/list     | mail/routes_send.rs     |
//! | GET  /cli/mail/approvals/show     | mail/routes_send.rs     |
//! | POST /cli/mail/approvals/approve  | mail/routes_send.rs     |
//! | POST /cli/mail/approvals/deny     | mail/routes_send.rs     |
//! | POST /cli/mail/credentials/keep   | mail/agent_creds.rs     |
//! | POST /cli/mail/address/person     | mail/agent_creds.rs     |
//! | POST /cli/mail/external/add       | mail/routes_external.rs |
//! | POST /cli/mail/external/remove    | mail/routes_external.rs |
//! | POST /cli/mail/link/oauth/start   | mail/routes_link_oauth.rs |
//! | POST /cli/mail/link/oauth/complete| mail/routes_link_oauth.rs |
//! | GET  /cli/mail/link/oauth/status  | mail/routes_link_oauth.rs |
//! | POST /cli/mail/oauth-config/set   | mail/routes_oauth_config.rs |
//! | POST /cli/mail/oauth-config/clear | mail/routes_oauth_config.rs |
//! | GET  /cli/mail/oauth-config       | mail/routes_oauth_config.rs |
//! | GET  /cli/mail/link/calendars     | mail/calendar_graph.rs  |
//! | POST /cli/mail/link/calendars     | mail/calendar_graph.rs  |
//! | POST /cli/mail/draft              | mail/routes_external.rs |
//! | GET  /cli/mail/inboxes            | mail/routes_access.rs   |
//! | POST /cli/mail/access/grant       | mail/routes_access.rs   |
//! | POST /cli/mail/access/revoke      | mail/routes_access.rs   |
//! | POST /cli/mail/access/set-primary | mail/routes_access.rs   |
//! | POST /cli/mail/access/set-level   | mail/routes_access.rs   |
//! | POST /cli/mail/access/set-manage  | mail/routes_access.rs   |
//! | POST /cli/mail/move               | mail/routes_messages.rs |
//! | POST /cli/mail/flag               | mail/routes_messages.rs |
//! | POST /cli/mail/archive            | mail/routes_messages.rs |
//! | POST /cli/mail/delete             | mail/routes_messages.rs |
//! | POST /cli/mail/folder/create      | mail/routes_messages.rs |
//! | POST /cli/mail/folder/rename      | mail/routes_messages.rs |
//! | GET  /cli/mail/folder/list        | mail/routes_messages.rs |
//! | GET  /cli/mail/quota              | mail/quota.rs          |
//! | POST /cli/mail/quota              | mail/quota.rs          |
//! | GET  /cli/mail/catchall           | mail/catchall.rs       |
//! | POST /cli/mail/catchall           | mail/catchall.rs       |
//! | GET  /cli/mail/alias              | mail/alias.rs          |
//! | POST /cli/mail/alias              | mail/alias.rs          |
//! | POST /cli/mail/alias/remove       | mail/alias.rs          |
//! | GET  /cli/mail/forward            | mail/forward.rs        |
//! | POST /cli/mail/forward            | mail/forward.rs        |
//! | POST /cli/mail/forward/add        | mail/forward.rs        |
//! | POST /cli/mail/forward/rm         | mail/forward.rs        |
//! | POST /cli/mail/forward/unset      | mail/forward.rs        |
//! | POST /cli/mail/forward/pause      | mail/forward.rs        |
//! | POST /cli/mail/forward/resume     | mail/forward.rs        |
//! | GET  /cli/mail/forwards           | mail/forward.rs        |
//! | POST /cli/mail/address/person-link| mail/forward.rs        |
//! | GET  /cli/mail/ooo                | mail/ooo.rs            |
//! | POST /cli/mail/ooo                | mail/ooo.rs            |
//! | POST /cli/mail/ooo/unset          | mail/ooo.rs            |
//! | GET  /cli/mail/footer             | mail/footer.rs         |
//! | POST /cli/mail/footer             | mail/footer.rs         |
//! | POST /cli/mail/footer/unset       | mail/footer.rs         |
//! | GET  /cli/mail/backup             | mail/backup.rs         |
//! | GET  /cli/mail/backup/plan        | mail/backup.rs         |
//! | POST /cli/mail/backup/set         | mail/backup.rs         |
//! | GET  /cli/mail/app-password       | mail/app_password.rs   |
//! | POST /cli/mail/app-password       | mail/app_password.rs   |
//! | POST /cli/mail/app-password/revoke| mail/app_password.rs   |
//! | GET  /cli/mail/dkim               | mail/dkim.rs           |
//! | POST /cli/mail/dkim               | mail/dkim.rs           |
//! | POST /cli/mail/dkim/rotate        | mail/dkim.rs           |
//! | POST /cli/mail/dkim/retire        | mail/dkim.rs           |
//! | GET  /cli/mail/dmarc              | mail/dmarc.rs          |
//! | POST /cli/mail/dmarc              | mail/dmarc.rs          |
//! | POST /cli/mail/dmarc/report-to    | mail/dmarc.rs          |
//! | GET  /cli/mail/ptr                | mail/ptr.rs            |
//! | POST /cli/mail/ptr                | mail/ptr.rs (show)     |
//! | POST /cli/mail/ptr/set            | mail/ptr.rs            |
//! | GET  /cli/mail/bans               | mail/bans.rs           |
//! | POST /cli/mail/bans               | mail/bans.rs (list)    |
//! | POST /cli/mail/bans/clear         | mail/bans.rs           |
//! | GET  /cli/mail/allowlist          | mail/bans.rs           |
//! | POST /cli/mail/allowlist          | mail/bans.rs (list)    |
//! | POST /cli/mail/allowlist/add      | mail/bans.rs           |
//! | POST /cli/mail/allowlist/remove   | mail/bans.rs           |
//! | GET  /cli/mail/bans/migrate       | mail/bans.rs (status)  |
//! | POST /cli/mail/bans/migrate       | mail/bans.rs           |
//! | POST /cli/mail/bans/migrate/restore | mail/bans.rs         |
//! | GET  /cli/mail/calendar/list      | mail/calendar.rs       |
//! | GET  /cli/mail/calendar/events    | mail/calendar.rs       |
//! | GET  /cli/mail/calendar/show      | mail/calendar.rs       |
//! | GET  /cli/mail/calendar/freebusy  | mail/calendar.rs       |
//! | GET  /cli/mail/calendar/wait      | mail/calendar.rs       |
//! | POST /cli/mail/calendar/create    | mail/calendar.rs       |
//! | POST /cli/mail/calendar/update    | mail/calendar.rs       |
//! | POST /cli/mail/calendar/delete    | mail/calendar.rs       |
//! | GET  /cli/mail/group              | mail/calendar_share.rs |
//! | POST /cli/mail/group              | mail/calendar_share.rs |
//! | GET  /cli/mail/group/members      | mail/calendar_share.rs |
//! | POST /cli/mail/group/members      | mail/calendar_share.rs |
//! | POST /cli/mail/group/delete       | mail/calendar_share.rs |
//! | POST /cli/mail/calendar/manage    | mail/calendar_share.rs |
//! | POST /cli/mail/calendar/share     | mail/calendar_share.rs |
//! | POST /cli/mail/calendar/unshare   | mail/calendar_share.rs |
//! | GET  /cli/mail/calendar/shares    | mail/calendar_share.rs |
//! | GET  /cli/mail/calendar/sharing   | mail/calendar_share.rs |
//! | POST /cli/mail/calendar/sharing   | mail/calendar_share.rs |
//!
//! (Family name is `mail`, deliberately NOT `inbox` — that collides
//! with K2's internal `/cli/inbox/*` queue, PRD §11.)
//!
//! Method gating follows the house rules (feedback_post_only_route_
//! guards): mutations are JSON-bodied POSTs listed in the dispatcher's
//! `post_allowed` allowlist + handled by [`dispatch_post`] behind
//! `require_post` + `token_ok` (+ `token_is_owner_or_admin` for the
//! owner-level paths — see the dispatcher's `/cli/mail/` arm); reads
//! are GETs through `crate::cli::dispatch` → [`dispatch`], which also
//! answers 405 for mutations reached via the GET chain.
//!
//! REAL as of S1+S2+S3+S4+S5: `/cli/mail/status` (the capability-
//! gating seam the Settings→Email page reads, pre-mortem #15),
//! `/cli/mail/preflight`, the server lifecycle mutations
//! (enable/disable/uninstall), the S2 domain family
//! (`domain/add|remove|check|list|show`), the S3 address family
//! (`address/create|delete|list`), the S4 read family
//! (`messages|read|attachments|wait` — note: the dispatcher gives
//! those four GETs their own `spawn_blocking` arm, since they dial
//! Stalwart over blocking reqwest and `wait` holds the request up to
//! 900 s), and the S5 send family (`send|reply|outbox|approvals/*` —
//! POSTs already run in the mail POST arm's `spawn_blocking`; the
//! `approvals/list` GET has its own dispatcher clause adding the
//! owner-or-admin gate, §11.1.3: owner verbs hard-fail for agent
//! tokens server-side). S6 completes the family: `config` +
//! `config/set` (the owner config surface) and `doctor` — GET = the
//! latest PERSISTED run (read-only, never probes), POST = run the
//! probes now (owner-level, in the POST arm's `spawn_blocking`:
//! blocking DNS/TCP/SMTP I/O). Every reserved path is now REAL.
//!
//! S9 extends the family with EXTERNAL assistant inboxes (PRD §17.5):
//! `external/add|remove` (owner POSTs) + `external/list` (owner GET,
//! own dispatcher clause like `approvals/list`) + `draft` (workspace-
//! token POST — the agent's save-a-reply-draft verb; it dials the
//! user's IMAP host, so it rides the POST arm's `spawn_blocking`).
//! Reads of external MESSAGES have no routes here — they flow through
//! the EXISTING `messages|read|attachments|wait` handlers via the
//! §17.5 `backend_for_address` seam.

use std::collections::HashMap;

use crate::cli_response::CliResponse;
use crate::mail::{
    routes_access, routes_addresses, routes_domains, routes_external, routes_link_oauth,
    routes_messages, routes_oauth_config, routes_send, routes_server,
};
use k2_core::brand::PRODUCT_NAME;
use k2_core::cli_name;

/// Mail-domain GET dispatch. Returns `Some(resp)` for a handled path,
/// `None` if the path isn't a mail route. Claims the WHOLE
/// `/cli/mail/` prefix: unknown sub-paths 404 here (clearer than the
/// top-level catch-all for a reserved family).
pub fn dispatch(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    if !path.starts_with("/cli/mail/") {
        return None;
    }
    let resp = match path {
        // ── Reads ───────────────────────────────────────────────────
        "/cli/mail/status" => routes_server::handle_status(params),
        // S1: read-only preflight checklist (PRD §5.1). GET-only by
        // design — it mutates nothing, so it is deliberately NOT in
        // the dispatcher's post_allowed list.
        "/cli/mail/preflight" => routes_server::handle_preflight(params),
        "/cli/mail/config" => routes_server::handle_config_get(params),
        // GET = the latest persisted run only; POST /cli/mail/doctor
        // (the probe run) arrives via dispatch_post — one path, two
        // methods, matching §11's `k2 mail doctor` verb.
        "/cli/mail/doctor" => routes_server::handle_doctor(params),
        "/cli/mail/domain/list" => routes_domains::handle_domain_list(params),
        "/cli/mail/domain/show" => routes_domains::handle_domain_show(params),
        "/cli/mail/address/list" => routes_addresses::handle_address_list(params),
        "/cli/mail/messages" => routes_messages::handle_messages(params),
        "/cli/mail/read" => routes_messages::handle_read(params),
        "/cli/mail/attachments" => routes_messages::handle_attachments(params),
        "/cli/mail/wait" => routes_messages::handle_wait(params),
        "/cli/mail/watch" => crate::mail::watch::routes::handle_status(params),
        "/cli/mail/watch/inbox" => crate::mail::watch::routes::handle_inbox(params),
        "/cli/mail/watch/log" => crate::mail::watch::routes::handle_log(params),
        "/cli/mail/outbox" => routes_send::handle_outbox(params),
        "/cli/mail/drafts" => crate::mail::drafts::handle_agent_drafts(params),
        "/cli/mail/approvals/list" => routes_send::handle_approvals_list(params),
        "/cli/mail/approvals/show" => routes_send::handle_approvals_show(params),
        // S11/E1: unified inbox catalog (agent view via proven principal
        // or residual project=; owner view — no identity — is
        // owner-or-admin-gated in the dispatcher's dual-auth arm).
        "/cli/mail/inboxes" => routes_access::handle_inboxes(params),
        // MCS1: what each inbox can do (same identity + owner rule as
        // inboxes; shares its dispatcher clause).
        "/cli/mail/capabilities" => routes_access::handle_capabilities(params),
        // 0081: list an inbox's folders (can_manage; workspace token).
        "/cli/mail/folder/list" => routes_messages::handle_folder_list(params),
        // O4: the OAuth-link long-poll target (owner-gated in the
        // dispatcher's own clause, like approvals/list). Returns only
        // {state, address?, hint?} — never a code/token.
        "/cli/mail/link/oauth/status" => routes_link_oauth::handle_link_oauth_status(params),
        // S1 BYO OAuth client: the owner reads their per-provider client
        // config (owner-gated in the dispatcher's own clause, like
        // approvals/list). Reports {source, clientId, secretSet} per
        // provider — NEVER the secret value.
        "/cli/mail/oauth-config" => routes_oauth_config::handle_oauth_config_get(params),
        "/cli/mail/quota" => crate::mail::quota::handle_quota_get(params),
        "/cli/mail/catchall" => crate::mail::catchall::handle_catchall_get(params),
        "/cli/mail/alias" => crate::mail::alias::handle_alias_list(params),
        "/cli/mail/forward" => crate::mail::forward::handle_forward_get(params),
        "/cli/mail/forwards" => crate::mail::forward::handle_forwards_list(params),
        "/cli/mail/ooo" => crate::mail::ooo::handle_ooo_get(params),
        "/cli/mail/footer" => crate::mail::footer::handle_footer_get(params),
        "/cli/mail/list" => crate::mail::lists::handle_list_get(params),
        "/cli/mail/list/members" => crate::mail::lists::handle_members_get(params),
        "/cli/mail/spam/quarantine" => crate::mail::spam::handle_quarantine_get(params),
        "/cli/mail/queue" => crate::mail::queue::handle_queue_get(params),
        "/cli/mail/acl" => crate::mail::acl::handle_acl_get(params),
        "/cli/mail/autoconfig" => crate::mail::autoconfig::handle_autoconfig_get(params),
        "/cli/mail/app-password" => crate::mail::app_password::handle_app_password_get(params),
        "/cli/mail/dkim" => crate::mail::dkim::handle_dkim_get(params),
        "/cli/mail/dmarc" => crate::mail::dmarc::handle_dmarc_get(params),
        "/cli/mail/ptr" => crate::mail::ptr::handle_ptr_show(params),
        "/cli/mail/bans" => crate::mail::bans::handle_bans_list(params),
        "/cli/mail/allowlist" => crate::mail::bans::handle_allowlist_list(params),
        "/cli/mail/bans/migrate" => crate::mail::bans::handle_migrate_status(params),
        // Calendars S2: owner DAV policy status (GET) — enable/disable
        // are the POST on the same path. Owner-only (is_owner_level_mutation).
        "/cli/mail/dav" => crate::mail::dav::handle_dav_get(params),
        // 0.46.6: read-only Sieve audit across every account (owner/admin,
        // is_owner_level_mutation; never the mail-manage toggle).
        "/cli/mail/sieve-audit" => crate::mail::sieve_lockdown::handle_audit_get(params),
        // MCS3: the owner's switch for calendars on LINKED inboxes (GET =
        // state; POST {enabled} sets it). Owner-only (is_owner_level_mutation).
        "/cli/mail/link/calendars" => {
            crate::mail::calendar_graph::handle_linked_calendars_get(params)
        }
        // CAL44: per-name certificates for the extra mail-family names
        // (GET = state; POST = issue/renew). Same gate as cert/renew.
        "/cli/mail/cert/names" => crate::mail::cert_names::handle_get(params),
        // Who owns the mail certificate (GET = state; POST = the owner
        // command {action: stalwart-acme}). Same gate as cert/renew.
        "/cli/mail/cert/owner" => crate::mail::cert_owner::handle_get(params),
        // S8 B1 backup: status (plain read) + the plan dry-run (mail-manage,
        // no side effects). The mode write is POST /cli/mail/backup/set.
        "/cli/mail/backup" => crate::mail::backup::handle_status_get(params),
        "/cli/mail/backup/plan" => crate::mail::backup::handle_plan(params),
        // Calendars S3: AGENT calendar reads (read level via k2 mail
        // access; NOT owner or mail_manage surfaces). `wait` long-polls —
        // the dispatcher already runs every /cli/mail/ GET in
        // spawn_blocking.
        "/cli/mail/calendar/list" => crate::mail::calendar::handle_list(params),
        "/cli/mail/calendar/events" => crate::mail::calendar::handle_events(params),
        "/cli/mail/calendar/show" => crate::mail::calendar::handle_show(params),
        "/cli/mail/calendar/freebusy" => crate::mail::calendar::handle_freebusy(params),
        "/cli/mail/calendar/wait" => crate::mail::calendar::handle_wait(params),
        // Calendar S1: which calendars a read-only link shows (POST = the
        // owner's add/remove).
        "/cli/mail/calendar/calendars" => crate::mail::calendar_link_routes::handle_calendars_get(params),
        // Calendars S4: groups + sharing (mail-manage surface; the
        // handlers refuse a change that widens the calling agent).
        "/cli/mail/group" => crate::mail::calendar_share::handle_group_get(params),
        "/cli/mail/group/members" => crate::mail::calendar_share::handle_group_members_get(params),
        "/cli/mail/calendar/shares" => crate::mail::calendar_share::handle_shares(params),
        "/cli/mail/calendar/sharing" => crate::mail::calendar_share::handle_sharing_get(params),
        // 0.45.1: the outbound settings K2 manages (mx route, DANE, who
        // set them). POST {dane: on} turns DANE back on. Same gate.
        "/cli/mail/outbound" => crate::mail::defaults::handle_get(params),

        // ── POST-only mutations reached via the GET chain → 405 ─────
        // (feedback_post_only_route_guards house rule.)
        "/cli/mail/server/enable"
        | "/cli/mail/server/disable"
        | "/cli/mail/server/rotate-admin"
        | "/cli/mail/server/uninstall"
        | "/cli/mail/server/upgrade"
        | "/cli/mail/config/set"
        | "/cli/mail/config/forward-new-per-day"
        | "/cli/mail/config/forward-copies-per-day"
        | "/cli/mail/config/forward-copies-per-hour"
        | "/cli/mail/domain/add"
        | "/cli/mail/domain/remove"
        | "/cli/mail/domain/check"
        | "/cli/mail/address/create"
        | "/cli/mail/address/delete"
        | "/cli/mail/address/password"
        | "/cli/mail/send"
        | "/cli/mail/reply"
        | "/cli/mail/forward-message"
        | "/cli/mail/outbox/cancel"
        | "/cli/mail/approvals/approve"
        | "/cli/mail/approvals/deny"
        | "/cli/mail/external/add"
        | "/cli/mail/external/remove"
        // `link/*` = the Settings UI's names for the same link-provisioning
        // handlers (the CLI verb is `k2 mail link`); aliased below.
        | "/cli/mail/link/add"
        | "/cli/mail/link/remove"
        // O4: begin / complete an OAuth link (POST-only; GET → 405).
        | "/cli/mail/link/oauth/start"
        | "/cli/mail/link/oauth/complete"
        // S1 BYO OAuth client set/clear (POST-only; GET on them → 405).
        | "/cli/mail/oauth-config/set"
        | "/cli/mail/oauth-config/clear"
        | "/cli/mail/access/grant"
        | "/cli/mail/access/revoke"
        | "/cli/mail/access/set-primary"
        | "/cli/mail/access/set-level"
        | "/cli/mail/access/set-manage"
        | "/cli/mail/move"
        | "/cli/mail/flag"
        | "/cli/mail/archive"
        | "/cli/mail/delete"
        | "/cli/mail/folder/create"
        | "/cli/mail/folder/rename"
        | "/cli/mail/draft"
        | "/cli/mail/draft/delete"
        | "/cli/mail/import"
        | "/cli/mail/cert/renew"
        | "/cli/mail/alias/remove"
        | "/cli/mail/forward/add"
        | "/cli/mail/forward/rm"
        | "/cli/mail/forward/unset"
        | "/cli/mail/forward/pause"
        | "/cli/mail/forward/resume"
        | "/cli/mail/address/person-link"
        | "/cli/mail/ooo/unset"
        | "/cli/mail/footer/unset"
        | "/cli/mail/list/delete"
        | "/cli/mail/spam/train"
        | "/cli/mail/spam/allow"
        | "/cli/mail/spam/block"
        | "/cli/mail/spam/quarantine/release"
        | "/cli/mail/spam/quarantine/discard"
        | "/cli/mail/queue/retry"
        | "/cli/mail/queue/drop"
        | "/cli/mail/acl/revoke"
        | "/cli/mail/app-password/revoke"
        | "/cli/mail/credentials/keep"
        | "/cli/mail/address/person"
        | "/cli/mail/dkim/rotate"
        | "/cli/mail/dkim/retire"
        | "/cli/mail/dmarc/report-to"
        | "/cli/mail/ptr/set"
        | "/cli/mail/profile"
        | "/cli/mail/bans/clear"
        | "/cli/mail/allowlist/add"
        | "/cli/mail/allowlist/remove"
        | "/cli/mail/bans/migrate/restore"
        | "/cli/mail/backup/set"
        // Calendars S3: draft-level event writes are POST-only.
        | "/cli/mail/calendar/create"
        | "/cli/mail/calendar/update"
        | "/cli/mail/calendar/delete"
        // Calendar S1: the link request posts a card (POST-only).
        | "/cli/mail/calendar/link-request"
        | "/cli/mail/access/calendar-privacy"
        // Calendars S4: POST-only mutations.
        | "/cli/mail/group/delete"
        | "/cli/mail/calendar/manage"
        | "/cli/mail/calendar/share"
        | "/cli/mail/calendar/unshare" => CliResponse::method_not_allowed(),

        _ => CliResponse::not_found(),
    };
    // 0.46.17: a linked inbox's session cap / provider cool-down answer
    // 429 inbox_busy / 503 inbox_throttled, whatever route met it.
    Some(crate::mail::imap_guard::rewrite_response(resp))
}

/// Dispatch a `/cli/mail/*` POST body to its per-concern handler.
/// Exact-match paths; unknown paths 404 (mirrors
/// `feedback_routes::dispatch_post`). The caller (the dispatcher's
/// `/cli/mail/` arm) has already enforced require_post + token_ok +
/// the owner-or-admin gate for owner-level paths.
pub fn dispatch_post(path: &str, body: &[u8]) -> CliResponse {
    dispatch_post_at(path, body, None)
}

/// Same as [`dispatch_post`], with the live daemon HTTP port for mail
/// Enable → `skin_door::apply` (dispatcher `state.port`).
pub fn dispatch_post_at(path: &str, body: &[u8], daemon_port: Option<u16>) -> CliResponse {
    let resp = match path {
        "/cli/mail/server/enable" => routes_server::handle_server_enable_at(body, daemon_port),
        "/cli/mail/server/disable" => routes_server::handle_server_disable(body),
        "/cli/mail/server/rotate-admin" => routes_server::handle_server_rotate_admin(body),
        "/cli/mail/server/uninstall" => routes_server::handle_server_uninstall(body),
        // Calendars S1: explicit Stalwart upgrade (owner/admin; never M5).
        "/cli/mail/server/upgrade" => routes_server::handle_server_upgrade(body),
        "/cli/mail/config/set" => routes_server::handle_config_set(body),
        "/cli/mail/config/forward-new-per-day" => crate::mail::forward::handle_forward_cap(body),
        "/cli/mail/config/forward-copies-per-day" => crate::mail::forward::handle_forward_copies_day(body),
        "/cli/mail/config/forward-copies-per-hour" => crate::mail::forward::handle_forward_copies_hour(body),
        "/cli/mail/doctor" => routes_server::handle_doctor_run(body),
        "/cli/mail/domain/add" => routes_domains::handle_domain_add(body),
        "/cli/mail/domain/remove" => routes_domains::handle_domain_remove(body),
        "/cli/mail/domain/check" => routes_domains::handle_domain_check(body),
        "/cli/mail/address/create" => routes_addresses::handle_address_create(body),
        "/cli/mail/address/delete" => routes_addresses::handle_address_delete(body),
        "/cli/mail/address/password" => routes_addresses::handle_address_password(body),
        "/cli/mail/send" => routes_send::handle_send(body),
        "/cli/mail/watch/set" => crate::mail::watch::routes::handle_set(body),
        "/cli/mail/watch/inboxes" => crate::mail::watch::routes::handle_inboxes(body),
        "/cli/mail/watch/vip" => crate::mail::watch::routes::handle_vip(body),
        "/cli/mail/watch/pause" => crate::mail::watch::routes::handle_pause(body),
        "/cli/mail/watch/pause-all" => crate::mail::watch::routes::handle_pause_all(body),
        "/cli/mail/watch/redeliver" => crate::mail::watch::routes::handle_redeliver(body),
        "/cli/mail/reply" => routes_send::handle_reply(body),
        "/cli/mail/forward-message" => routes_send::handle_forward_message(body),
        "/cli/mail/outbox/cancel" => routes_send::handle_outbox_cancel(body),
        "/cli/mail/approvals/approve" => routes_send::handle_approvals_approve(body),
        "/cli/mail/approvals/deny" => routes_send::handle_approvals_deny(body),
        "/cli/mail/external/add" => routes_external::handle_external_add(body),
        "/cli/mail/external/remove" => routes_external::handle_external_remove(body),
        // `link/*` aliases — the Settings → Email Link UI POSTs these names
        // for the same link-provisioning handlers the `k2 mail link` CLI uses
        // via `external/*`. Same handlers, no behavior difference.
        "/cli/mail/link/add" => routes_external::handle_external_add(body),
        "/cli/mail/link/remove" => routes_external::handle_external_remove(body),
        // O4: begin / complete an OAuth link (Gmail loopback / Microsoft
        // device flow / remote client-capture complete).
        // Owner-gated (is_owner_level_mutation's /cli/mail/link/oauth/
        // prefix); the server-side flow runs in this arm's spawn_blocking.
        "/cli/mail/link/oauth/start" => routes_link_oauth::handle_link_oauth_start(body),
        "/cli/mail/link/oauth/complete" => routes_link_oauth::handle_link_oauth_complete(body),
        // S1 BYO OAuth client: owner sets/clears their per-provider client.
        "/cli/mail/oauth-config/set" => routes_oauth_config::handle_oauth_config_set(body),
        "/cli/mail/oauth-config/clear" => routes_oauth_config::handle_oauth_config_clear(body),
        "/cli/mail/access/grant" => routes_access::handle_grant(body),
        "/cli/mail/access/revoke" => routes_access::handle_revoke(body),
        "/cli/mail/access/set-primary" => routes_access::handle_set_primary(body),
        "/cli/mail/access/set-level" => routes_access::handle_set_level(body),
        "/cli/mail/access/set-manage" => routes_access::handle_set_manage(body),
        // Calendar S1 (§3.2): per-workspace "omit event descriptions".
        "/cli/mail/access/calendar-privacy" => routes_access::handle_calendar_privacy(body),
        // 0081 management/delete action verbs (workspace token; can_manage
        // / can_delete gated in the handlers, NOT owner-level).
        "/cli/mail/move" => routes_messages::handle_move(body),
        "/cli/mail/flag" => routes_messages::handle_flag(body),
        "/cli/mail/archive" => routes_messages::handle_archive(body),
        "/cli/mail/delete" => routes_messages::handle_delete(body),
        "/cli/mail/folder/create" => routes_messages::handle_folder_create(body),
        "/cli/mail/folder/rename" => routes_messages::handle_folder_rename(body),
        "/cli/mail/draft" => routes_external::handle_draft(body),
        // 0.46.17: an agent deletes a draft it saved (`k2 mail draft delete`).
        "/cli/mail/draft/delete" => crate::mail::draft_delete::handle_draft_delete(body),
        "/cli/mail/import" => crate::mail::import::handle_import(body),
        "/cli/mail/quota" => crate::mail::quota::handle_quota_set(body),
        "/cli/mail/catchall" => crate::mail::catchall::handle_catchall_post(body),
        "/cli/mail/alias" => crate::mail::alias::handle_alias_add(body),
        "/cli/mail/alias/remove" => crate::mail::alias::handle_alias_remove(body),
        "/cli/mail/forward" => crate::mail::forward::handle_forward_set(body),
        "/cli/mail/forward/add" => crate::mail::forward::handle_forward_add(body),
        "/cli/mail/forward/rm" => crate::mail::forward::handle_forward_rm(body),
        "/cli/mail/forward/unset" => crate::mail::forward::handle_forward_unset(body),
        "/cli/mail/forward/pause" => crate::mail::forward::handle_forward_pause(body),
        "/cli/mail/forward/resume" => crate::mail::forward::handle_forward_resume(body),
        "/cli/mail/address/person-link" => crate::mail::forward::handle_person_link(body),
        "/cli/mail/ooo" => crate::mail::ooo::handle_ooo_set(body),
        "/cli/mail/ooo/unset" => crate::mail::ooo::handle_ooo_unset(body),
        "/cli/mail/footer" => crate::mail::footer::handle_footer_set(body),
        "/cli/mail/footer/unset" => crate::mail::footer::handle_footer_unset(body),
        "/cli/mail/app-password" => crate::mail::app_password::handle_app_password_add(body),
        "/cli/mail/app-password/revoke" => {
            crate::mail::app_password::handle_app_password_revoke(body)
        }
        "/cli/mail/credentials/keep" => crate::mail::agent_creds::handle_credentials_keep(body),
        "/cli/mail/address/person" => crate::mail::agent_creds::handle_address_person(body),
        "/cli/mail/cert/renew" => routes_server::handle_cert_renew(body),
        "/cli/mail/cert/names" => crate::mail::cert_names::handle_post(body),
        "/cli/mail/cert/owner" => crate::mail::cert_owner::handle_post(body),
        "/cli/mail/outbound" => crate::mail::defaults::handle_post(body),
        "/cli/mail/list" => crate::mail::lists::handle_list_create(body),
        "/cli/mail/list/members" => crate::mail::lists::handle_members_post(body),
        "/cli/mail/list/delete" => crate::mail::lists::handle_list_delete(body),
        "/cli/mail/spam/train" => crate::mail::spam::handle_train(body),
        "/cli/mail/spam/allow" => crate::mail::spam::handle_allow(body),
        "/cli/mail/spam/block" => crate::mail::spam::handle_block(body),
        "/cli/mail/spam/quarantine/release" => crate::mail::spam::handle_quarantine_release(body),
        "/cli/mail/spam/quarantine/discard" => crate::mail::spam::handle_quarantine_discard(body),
        "/cli/mail/queue/retry" => crate::mail::queue::handle_retry(body),
        "/cli/mail/queue/drop" => crate::mail::queue::handle_drop(body),
        "/cli/mail/acl" => crate::mail::acl::handle_acl_grant(body),
        "/cli/mail/acl/revoke" => crate::mail::acl::handle_acl_revoke(body),
        "/cli/mail/autoconfig" => crate::mail::autoconfig::handle_autoconfig_apply(body),
        "/cli/mail/dkim" | "/cli/mail/dkim/rotate" => crate::mail::dkim::handle_dkim_rotate(body),
        "/cli/mail/dkim/retire" => crate::mail::dkim::handle_dkim_retire(body),
        "/cli/mail/dmarc" | "/cli/mail/dmarc/report-to" => {
            crate::mail::dmarc::handle_dmarc_report_to(body)
        }
        // Dual GET+POST show; set is a separate path.
        "/cli/mail/ptr" => crate::mail::ptr::handle_ptr_show_post(body),
        "/cli/mail/ptr/set" => crate::mail::ptr::handle_ptr_set(body),
        "/cli/mail/bans" => crate::mail::bans::handle_bans_list_post(body),
        "/cli/mail/bans/clear" => crate::mail::bans::handle_bans_clear(body),
        "/cli/mail/allowlist" => crate::mail::bans::handle_allowlist_list_post(body),
        "/cli/mail/allowlist/add" => crate::mail::bans::handle_allowlist_add(body),
        "/cli/mail/allowlist/remove" => crate::mail::bans::handle_allowlist_remove(body),
        "/cli/mail/bans/migrate" => crate::mail::bans::handle_migrate_post(body),
        "/cli/mail/bans/migrate/restore" => crate::mail::bans::handle_migrate_restore(body),
        // Calendars S2: {action: status|enable|disable, files?: on|off}.
        "/cli/mail/dav" => crate::mail::dav::handle_dav_post(body),
        // MCS3: {enabled: true|false} — calendars on linked inboxes.
        "/cli/mail/link/calendars" => {
            crate::mail::calendar_graph::handle_linked_calendars_post(body)
        }
        // Calendars S6: Apple setup profile — mints a fresh app password
        // into an unsigned .mobileconfig. Owner/admin (is_owner_level_mutation).
        "/cli/mail/profile" => crate::mail::profile::handle_profile(body),
        // S8 B1: choose the box's backup mode (mail-manage; nothing runs yet).
        "/cli/mail/backup/set" => crate::mail::backup::handle_set(body),
        // Calendars S3: agent event writes (draft level via k2 mail
        // access; never email). Each handler also refuses a GET-shaped
        // call itself — the 405 above is the GET chain's answer.
        "/cli/mail/calendar/create" => crate::mail::calendar::handle_create(body),
        "/cli/mail/calendar/update" => crate::mail::calendar::handle_update(body),
        "/cli/mail/calendar/delete" => crate::mail::calendar::handle_delete(body),
        // Calendars S4: groups + sharing (mail-manage; self-widening by
        // an agent is refused in the handlers).
        "/cli/mail/group" => crate::mail::calendar_share::handle_group_create(body),
        "/cli/mail/group/members" => crate::mail::calendar_share::handle_group_members(body),
        "/cli/mail/group/delete" => crate::mail::calendar_share::handle_group_delete(body),
        "/cli/mail/calendar/manage" => crate::mail::calendar_share::handle_manage(body),
        "/cli/mail/calendar/share" => crate::mail::calendar_share::handle_share(body),
        "/cli/mail/calendar/unshare" => crate::mail::calendar_share::handle_unshare(body),
        "/cli/mail/calendar/sharing" => crate::mail::calendar_share::handle_sharing_post(body),
        // Calendar S1: the owner's per-link calendar opt-ins, and an
        // agent's request for a read-only link (a card).
        "/cli/mail/calendar/calendars" => crate::mail::calendar_link_routes::handle_calendars_post(body),
        "/cli/mail/calendar/link-request" => crate::mail::calendar_link_routes::handle_link_request(body),
        _ => CliResponse::not_found(),
    };
    crate::mail::imap_guard::rewrite_response(resp)
}

/// Owner-level `/cli/mail/*` mutations — the paths the dispatcher's
/// POST arm additionally gates with `token_is_owner_or_admin` (PRD
/// §10: server enable/disable/uninstall + domain add/remove/check +
/// mode/relay config + approvals + S9 external-inbox CRUD =
/// owner-or-admin; address create/delete + send/reply + S9 `draft`
/// stay workspace-token so agents can act).
pub fn is_owner_level_mutation(path: &str) -> bool {
    path.starts_with("/cli/mail/server/")
        || path.starts_with("/cli/mail/domain/")
        || path.starts_with("/cli/mail/config/")
        || path.starts_with("/cli/mail/approvals/")
        // S9: connecting/removing the user's OWN external account is
        // owner surface (it binds credentials + a workspace); the
        // agent verb on that inbox is `draft`, which is deliberately
        // NOT in this set.
        || path.starts_with("/cli/mail/external/")
        // O4: beginning an OAuth link (Gmail/Microsoft) is owner surface
        // (it binds tokens + a workspace). The `status` GET is owner-gated
        // separately in the dispatcher; it never reaches this classifier.
        || path.starts_with("/cli/mail/link/oauth/")
        // S1: bring-your-own OAuth client set/clear is owner surface (it
        // stores the owner's OAuth client id + a token-grade secret). The
        // GET is owner-gated separately in the dispatcher; it never reaches
        // this classifier (the prefix has a trailing slash so it matches
        // only /cli/mail/oauth-config/{set,clear}).
        || path.starts_with("/cli/mail/oauth-config/")
        // S11: the PRIMARY/owner access-management surface (grant /
        // revoke / set-primary / set-level) is owner-or-admin.
        || path.starts_with("/cli/mail/access/")
        // The doctor RUN (POST /cli/mail/doctor) is an owner verb
        // (§11/§11.1.3); the GET on the same path is a plain read and
        // never reaches this classifier (it only sees POSTs).
        || path == "/cli/mail/doctor"
        // Calendars S2 (CAL6/CAL22): the host-wide DAV policy (CalDAV,
        // CardDAV, WebDAV files for every hosted address) is owner/admin
        // only — GET status and POST enable/disable alike. Deliberately
        // NOT in is_mail_manage_surface: the per-workspace "agents manage
        // hosted mail" toggle must never open it.
        || path == "/cli/mail/dav"
        // MCS3: the per-box switch for calendars on LINKED inboxes is
        // owner/admin only — GET status and POST on|off alike — and never
        // opened by the M5 toggle. (Agent passports are also denied by the
        // `/cli/mail/link/` session-token prefix.)
        || path == "/cli/mail/link/calendars"
        // Calendars S6 (CAL6): an Apple setup profile mints a credential
        // for a person's mailbox — owner/admin only, never the M5 toggle.
        || path == "/cli/mail/profile"
        // 0.46.6: the Sieve audit reads every mailbox's filter scripts —
        // owner/admin only (GET-only), never the M5 toggle.
        || path == "/cli/mail/sieve-audit"
}

/// Owner/admin hostmail surfaces (POST + GET) that a valid scoped agent
/// passport must not drive. Broader than [`is_owner_level_mutation`]:
/// includes read-only owner GETs (`/cli/mail/config`, oauth-config, …)
/// that match the session_token DENY_PREFIXES for hostmail.
///
/// #34: when a valid scoped token hits these paths, answer `owner_only`
/// exit-3 teaching — not opaque "invalid or missing token".
pub fn is_mail_owner_surface(path: &str) -> bool {
    is_owner_level_mutation(path)
        // GET config / oauth-config (no trailing slash — not covered by
        // the mutation prefixes that end in `/`).
        || path == "/cli/mail/config"
        || path == "/cli/mail/oauth-config"
        // link/* aliases for external (DENY_PREFIX `/cli/mail/link/`).
        || path.starts_with("/cli/mail/link/")
        // Toggle writer: agents cannot self-grant.
        || path == "/cli/mail-manage"
        || path == "/cli/mail/import"
        || path == "/cli/mail/cert/renew"
        || path == "/cli/mail/cert/names"
        || path == "/cli/mail/cert/owner"
        || path == "/cli/mail/outbound"
        || path == "/cli/mail/server/rotate-admin"
}

/// `GET /cli/mail/domain/list` uses client `project=` to pick the owner
/// table (no param) vs the agent verified-only view (`k2 mail domains`).
/// `stamp_principal` always writes `project` for a scoped cell — that
/// must not flip `k2 hostmail domain list` onto the agent view (H8).
/// Capture the client keys BEFORE stamp; restore (or strip) after.
pub fn restore_domain_list_audience(
    path: &str,
    params: &mut HashMap<String, String>,
    client_project: Option<String>,
) {
    if path != "/cli/mail/domain/list" {
        return;
    }
    match client_project.filter(|s| !s.trim().is_empty()) {
        Some(t) => {
            params.insert("project".to_string(), t.clone());
            params.insert("project_path".to_string(), t);
        }
        None => {
            params.remove("project");
            params.remove("project_path");
        }
    }
}

/// Snapshot of client `project` / `project_path` before identity stamp.
pub fn client_project_param(params: &HashMap<String, String>) -> Option<String> {
    ["project", "project_path"]
        .iter()
        .find_map(|k| params.get(*k))
        .cloned()
        .filter(|s| !s.trim().is_empty())
}

/// M5 hostmail manage paths the workspace toggle can open for a scoped
/// passport. Exact paths only — never prefix `/cli/mail/server/` or
/// `/cli/mail/domain/` (uninstall / remove stay M6). C5b (C21/C31)
/// adds access/doctor/approvals/config-set/import; leftover M6 stays
/// owner.
pub fn is_mail_manage_surface(path: &str) -> bool {
    matches!(
        path,
        "/cli/mail/server/enable"
            | "/cli/mail/server/disable"
            | "/cli/mail/domain/list"
            | "/cli/mail/domain/show"
            | "/cli/mail/domain/add"
            | "/cli/mail/domain/check"
            | "/cli/mail/access/grant"
            | "/cli/mail/access/revoke"
            | "/cli/mail/access/set-primary"
            | "/cli/mail/access/set-level"
            | "/cli/mail/access/set-manage"
            | "/cli/mail/doctor"
            | "/cli/mail/approvals/list"
            | "/cli/mail/approvals/show"
            | "/cli/mail/approvals/approve"
            | "/cli/mail/approvals/deny"
            | "/cli/mail/config/set"
            | "/cli/mail/import"
            | "/cli/mail/quota"
            | "/cli/mail/catchall"
            | "/cli/mail/alias"
            | "/cli/mail/alias/remove"
            | "/cli/mail/forward"
            | "/cli/mail/forward/add"
            | "/cli/mail/forward/rm"
            | "/cli/mail/forward/unset"
            | "/cli/mail/forward/pause"
            | "/cli/mail/forward/resume"
            | "/cli/mail/ooo"
            | "/cli/mail/ooo/unset"
            | "/cli/mail/footer"
            | "/cli/mail/footer/unset"
            | "/cli/mail/cert/renew"
            | "/cli/mail/cert/names"
            | "/cli/mail/cert/owner"
            | "/cli/mail/outbound"
            | "/cli/mail/server/rotate-admin"
            | "/cli/mail/address/password"
            | "/cli/mail/list"
            | "/cli/mail/list/members"
            | "/cli/mail/list/delete"
            | "/cli/mail/spam/train"
            | "/cli/mail/spam/allow"
            | "/cli/mail/spam/block"
            | "/cli/mail/spam/quarantine"
            | "/cli/mail/spam/quarantine/release"
            | "/cli/mail/spam/quarantine/discard"
            | "/cli/mail/queue"
            | "/cli/mail/queue/retry"
            | "/cli/mail/queue/drop"
            | "/cli/mail/acl"
            | "/cli/mail/acl/revoke"
            | "/cli/mail/autoconfig"
            | "/cli/mail/app-password"
            | "/cli/mail/app-password/revoke"
            // 0.45.0: IT-agent credential verbs (self-elevation refused in
            // the handlers, see mail::agent_creds).
            | "/cli/mail/credentials/keep"
            | "/cli/mail/address/person"
            | "/cli/mail/dkim"
            | "/cli/mail/dkim/rotate"
            | "/cli/mail/dkim/retire"
            | "/cli/mail/dmarc"
            | "/cli/mail/dmarc/report-to"
            | "/cli/mail/ptr"
            | "/cli/mail/ptr/set"
            | "/cli/mail/bans"
            | "/cli/mail/bans/clear"
            | "/cli/mail/allowlist"
            | "/cli/mail/allowlist/add"
            | "/cli/mail/allowlist/remove"
            | "/cli/mail/bans/migrate"
            | "/cli/mail/bans/migrate/restore"
            // S8 B1 backup (PRD §10a): the box's it-email agent plans and
            // sets mode/retention/window. Status is a plain read; restore and
            // the offsite destination are not here (owner-only, later slices).
            | "/cli/mail/backup/plan"
            | "/cli/mail/backup/set"
            // Calendars S4 (Rosson's 0.45.0 rule): groups and calendar
            // sharing — an IT agent may change any calendar permission;
            // the handlers refuse only a change that widens the calling
            // agent's own access (agent_creds::refuse_self_widening).
            | "/cli/mail/group"
            | "/cli/mail/group/members"
            | "/cli/mail/group/delete"
            | "/cli/mail/calendar/manage"
            | "/cli/mail/calendar/share"
            | "/cli/mail/calendar/unshare"
            | "/cli/mail/calendar/shares"
            | "/cli/mail/calendar/sharing"
    )
}

const OWNER_ONLY_HINT: &str = concat!("requires owner/admin — ask your human (", cli_name!(), " hostmail and mail access/link/domain/server/config/approvals/doctor are owner surfaces)");

const OWNER_ONLY_MANAGE_HINT: &str = concat!("requires owner/admin — ask your human (", cli_name!(), " hostmail and mail access/link/domain/server/config/approvals/doctor are owner surfaces). To let this workspace's agent manage hosted mail: Settings → Workspaces / Agents → (this workspace) → Permissions → Hosted mail → \"Let this agent manage hosted mail\".");

/// C33: flag-on leftover M6 names the missing verb, not the Settings toggle.
fn leftover_m6_hint(path: &str) -> String {
    let verb = if path == "/cli/mail/server/uninstall" {
        concat!(cli_name!(), " hostmail uninstall")
    } else if path == "/cli/mail/server/upgrade" {
        concat!(cli_name!(), " hostmail upgrade")
    } else if path == "/cli/mail/domain/remove" {
        concat!(cli_name!(), " hostmail domain remove")
    } else if path.starts_with("/cli/mail/oauth-config") {
        concat!(cli_name!(), " mail oauth-config")
    } else if path.starts_with("/cli/mail/link/") {
        concat!(cli_name!(), " mail link")
    } else if path.starts_with("/cli/mail/external/") {
        concat!(cli_name!(), " mail link")
    } else if path == "/cli/mail-manage" {
        "POST /cli/mail-manage"
    } else if path == "/cli/mail/dav" {
        concat!(cli_name!(), " hostmail calendar")
    } else if path == "/cli/mail/profile" {
        concat!(cli_name!(), " hostmail profile")
    } else if path == "/cli/mail/sieve-audit" {
        concat!(cli_name!(), " hostmail audit-sieve")
    } else {
        path
    };
    format!("requires owner/admin — '{verb}' stays owner-only. Ask your human.")
}

fn owner_only_with_hint(hint: &str) -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": {
                "code": "owner_only",
                "hint": hint,
            },
        })
        .to_string(),
    }
}

/// Stable teaching response for agent tokens on hostmail / mail-owner
/// surfaces (GH #34). CLI maps `owner_only` + 403 → exit 3.
pub fn owner_only_response() -> crate::cli_response::CliResponse {
    owner_only_with_hint(OWNER_ONLY_HINT)
}

/// Teaching response for M5 hostmail manage when a valid scoped hook
/// hits a workspace whose hosted-mail toggle is OFF. 0.46.1: it names
/// the workspace K2 checked — the toggle is per workspace, and a human
/// who turned it on for another workspace could not tell (partii on a
/// customer box). `workspace_path` None = the passport's workspace is not
/// registered here. The checked workspace also rides `error.workspace`.
pub fn owner_only_manage_response_for(
    workspace_path: Option<&str>,
    workspace_uuid: &str,
) -> crate::cli_response::CliResponse {
    let (hint, ws) = match workspace_path {
        Some(p) => {
            let name = std::path::Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(p);
            (
                format!(
                    "{OWNER_ONLY_MANAGE_HINT} {PRODUCT_NAME} checked workspace '{name}' ({p}): its \
                     toggle is off. It is per workspace, so turn it on for '{name}' itself."
                ),
                serde_json::json!({ "name": name, "path": p, "id": workspace_uuid }),
            )
        }
        None => (
            format!(
                "{OWNER_ONLY_MANAGE_HINT} This session's workspace ({workspace_uuid}) is not \
                 registered on this host, so there is no toggle to check."
            ),
            serde_json::json!({ "name": null, "path": null, "id": workspace_uuid }),
        ),
    };
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "owner_only", "hint": hint, "workspace": ws },
        })
        .to_string(),
    }
}

/// M15 extra gate after dual-auth. M5 is allowed iff owner-or-admin
/// **or** (scoped `HookPrincipal` AND `mail_manage_allowed_for_path` on
/// that principal's workspace). Flag does not replace Admin. M6 stay
/// owner-or-admin only. Flag key is principal uuid → path, never client
/// `project=`. Used by the TCP extra gate **and** the cell UDS mail arm.
pub fn mail_manage_authorized(
    path: &str,
    is_owner_or_admin: bool,
    principal: Option<&crate::session_token::HookPrincipal>,
) -> Result<(), crate::cli_response::CliResponse> {
    let needs_gate = is_owner_level_mutation(path) || is_mail_manage_surface(path);
    if !needs_gate {
        return Ok(());
    }
    if is_owner_or_admin {
        return Ok(());
    }
    if is_mail_manage_surface(path) {
        if let Some(p) = principal {
            let ws_path = crate::workspace_msg::resolve_workspace(&p.workspace_uuid);
            if ws_path
                .as_deref()
                .is_some_and(k2_core::workspace::settings::mail_manage_allowed_for_path)
            {
                return Ok(());
            }
            return Err(owner_only_manage_response_for(ws_path.as_deref(), &p.workspace_uuid));
        }
        return Err(owner_only_response());
    }
    Err(owner_only_with_hint(&leftover_m6_hint(path)))
}

fn enable_field(v: &serde_json::Value) -> Option<bool> {
    let raw = v.get("enable")?;
    if let Some(n) = raw.as_i64() {
        return match n {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
    }
    if let Some(s) = raw.as_str() {
        return match s.trim() {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
    }
    None
}

/// `POST /cli/mail-manage` `{project, enable: 0|1}` — owner-or-admin
/// writer for `projects.mail_manage_enabled`. Not `workspace/set`.
pub fn handle_mail_manage(body: &[u8]) -> crate::cli_response::CliResponse {
    let v: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) if body.iter().all(|b| b.is_ascii_whitespace()) => serde_json::json!({}),
        Err(e) => {
            return crate::cli_response::CliResponse::bad_request(format!("invalid JSON body: {e}"))
        }
    };
    let project = v
        .get("project")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(project) = project else {
        return crate::cli_response::CliResponse::bad_request("missing project");
    };
    let Some(enable) = enable_field(&v) else {
        return crate::cli_response::CliResponse::bad_request("enable must be 0 or 1");
    };
    let Some(path) = crate::workspace_msg::resolve_workspace(project) else {
        return crate::workspace_routes::workspace_not_found_response(project);
    };
    match k2_core::workspace::settings::set_mail_manage_enabled(&path, enable) {
        Ok(()) => {
            k2_core::agent_hooks::emit(
                k2_core::agent_hooks::HookEvent::SyncProjects,
                serde_json::Value::Null,
            );
            crate::cli_response::CliResponse::ok_json(
                serde_json::json!({
                    "success": true,
                    "mailManageEnabled": enable,
                })
                .to_string(),
            )
        }
        Err(e) => crate::cli_response::CliResponse::bad_request(e),
    }
}

/// The route-level entry for `POST /cli/mail-manage` as `who` (permission
/// cards, prd-agent-settings-cards-v1 §6.4, C15). The route's floor lives
/// in the dispatcher (`token_is_owner_or_admin`) and route_policy (Admin);
/// both are checked again here with the answerer's current role, then
/// [`handle_mail_manage`] runs as on the Settings door.
pub(crate) fn mail_manage_entry(
    who: &crate::permission::actions::Answerer,
    project_path: &str,
    enable: bool,
) -> crate::cli_response::CliResponse {
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/mail-manage") {
        return r;
    }
    // A K5 Admin Agent got past the floor only with its ticket for this
    // route (`route_floor`); it is never an owner or an admin.
    let ticketed = matches!(who, crate::permission::actions::Answerer::AdminAgent(a) if crate::admin_agent::ticket::admits_route(a, "/cli/mail-manage"));
    if !ticketed && !crate::permission::actions::switches::owner_or_admin(who) {
        // The dispatcher's answer to a person below owner-or-admin.
        return crate::cli_response::CliResponse::forbidden();
    }
    handle_mail_manage(serde_json::json!({ "project": project_path, "enable": i64::from(enable) }).to_string().as_bytes())
}

/// The route-level entry for "Let this agent send email": `POST
/// /cli/mail/config/set {workspace, agentSend}` (what Settings writes), as
/// `who` (route_policy's Admin floor, checked again here).
pub(crate) fn mail_send_mode_entry(
    who: &crate::permission::actions::Answerer,
    project_path: &str,
    mode: &str,
) -> crate::cli_response::CliResponse {
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/mail/config/set") {
        return r;
    }
    routes_server::handle_config_set(
        serde_json::json!({ "workspace": project_path, "agentSend": mode }).to_string().as_bytes(),
    )
}

/// The `mail.address-cap` card's writer (0.46.18): `POST
/// /cli/mail/config/set {workspace, addressCap}` as the person who clicked
/// (`cap` is a number, `0` = unlimited, or `"none"` to clear), after the
/// route's own floor.
pub(crate) fn mail_address_cap_entry(
    who: &crate::permission::actions::Answerer,
    project_path: &str,
    cap: serde_json::Value,
) -> crate::cli_response::CliResponse {
    if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/mail/config/set") {
        return r;
    }
    routes_server::handle_config_set(
        serde_json::json!({ "workspace": project_path, "addressCap": cap }).to_string().as_bytes(),
    )
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — shim wiring
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

    #[test]
    fn restore_domain_list_audience_strips_stamped_project() {
        let mut params = HashMap::new();
        params.insert("project".to_string(), "/stamped/ws".to_string());
        params.insert("project_path".to_string(), "/stamped/ws".to_string());
        restore_domain_list_audience("/cli/mail/domain/list", &mut params, None);
        assert!(
            params.get("project").is_none(),
            "H8: hostmail domain list must not inherit stamp_principal project="
        );
        assert!(params.get("project_path").is_none());

        let mut params = HashMap::new();
        params.insert("project".to_string(), "/stamped/ws".to_string());
        restore_domain_list_audience(
            "/cli/mail/domain/list",
            &mut params,
            Some("/client/ws".to_string()),
        );
        assert_eq!(
            params.get("project").map(String::as_str),
            Some("/client/ws")
        );
        assert_eq!(
            params.get("project_path").map(String::as_str),
            Some("/client/ws")
        );

        let mut params = HashMap::new();
        params.insert("project".to_string(), "/stamped/ws".to_string());
        restore_domain_list_audience("/cli/mail/status", &mut params, None);
        assert_eq!(
            params.get("project").map(String::as_str),
            Some("/stamped/ws"),
            "other mail GETs keep the stamp"
        );
    }

    /// GH #34: hostmail / access / link / config GETs are owner surfaces
    /// even when not in the POST-only mutation classifier (no trailing
    /// slash on config/oauth-config; link/* aliases).
    #[test]
    fn is_mail_owner_surface_covers_hostmail_and_access() {
        for p in [
            "/cli/mail/domain/list",
            "/cli/mail/domain/add",
            "/cli/mail/server/enable",
            "/cli/mail/config",
            "/cli/mail/config/set",
            "/cli/mail/oauth-config",
            "/cli/mail/approvals/list",
            "/cli/mail/access/grant",
            "/cli/mail/link/oauth/start",
            "/cli/mail/doctor",
            "/cli/mail-manage",
        ] {
            assert!(is_mail_owner_surface(p), "expected owner surface: {p}");
        }
        // Agent mail verbs stay open (not owner surface).
        for p in [
            "/cli/mail/messages",
            "/cli/mail/inboxes",
            "/cli/mail/send",
            "/cli/mail/status",
            "/cli/mail/read",
        ] {
            assert!(!is_mail_owner_surface(p), "must NOT be owner surface: {p}");
        }
    }

    #[test]
    fn owner_only_response_has_stable_code_and_403() {
        let r = owner_only_response();
        assert_eq!(r.status, "403 Forbidden");
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "owner_only");
        let hint = v["error"]["hint"].as_str().unwrap_or("");
        assert!(
            hint.contains("owner") || hint.contains("human"),
            "hint should teach owner/human: {hint}"
        );
        assert!(
            !hint.contains("Let this agent manage hosted mail"),
            "generic hint must not name the Settings row: {hint}"
        );
    }

    #[test]
    fn is_mail_manage_surface_is_exact_m5() {
        for p in [
            "/cli/mail/server/enable",
            "/cli/mail/server/disable",
            "/cli/mail/domain/list",
            "/cli/mail/domain/show",
            "/cli/mail/domain/add",
            "/cli/mail/domain/check",
            "/cli/mail/access/grant",
            "/cli/mail/access/revoke",
            "/cli/mail/access/set-primary",
            "/cli/mail/access/set-level",
            "/cli/mail/access/set-manage",
            "/cli/mail/doctor",
            "/cli/mail/approvals/list",
            "/cli/mail/approvals/show",
            "/cli/mail/approvals/approve",
            "/cli/mail/approvals/deny",
            "/cli/mail/config/set",
            "/cli/mail/import",
            "/cli/mail/quota",
            "/cli/mail/catchall",
            "/cli/mail/alias",
            "/cli/mail/alias/remove",
            "/cli/mail/forward",
            "/cli/mail/forward/add",
            "/cli/mail/forward/rm",
            "/cli/mail/forward/unset",
            "/cli/mail/ooo",
            "/cli/mail/ooo/unset",
            "/cli/mail/footer",
            "/cli/mail/footer/unset",
            "/cli/mail/cert/renew",
            "/cli/mail/server/rotate-admin",
            "/cli/mail/address/password",
            "/cli/mail/list",
            "/cli/mail/list/members",
            "/cli/mail/list/delete",
            "/cli/mail/spam/train",
            "/cli/mail/spam/allow",
            "/cli/mail/spam/block",
            "/cli/mail/spam/quarantine",
            "/cli/mail/spam/quarantine/release",
            "/cli/mail/spam/quarantine/discard",
            "/cli/mail/queue",
            "/cli/mail/queue/retry",
            "/cli/mail/queue/drop",
            "/cli/mail/acl",
            "/cli/mail/acl/revoke",
            "/cli/mail/autoconfig",
            "/cli/mail/app-password",
            "/cli/mail/app-password/revoke",
            "/cli/mail/dkim",
            "/cli/mail/dkim/rotate",
            "/cli/mail/dkim/retire",
            "/cli/mail/dmarc",
            "/cli/mail/dmarc/report-to",
            "/cli/mail/ptr",
            "/cli/mail/ptr/set",
            "/cli/mail/bans",
            "/cli/mail/bans/clear",
            "/cli/mail/allowlist",
            "/cli/mail/allowlist/add",
            "/cli/mail/allowlist/remove",
            "/cli/mail/bans/migrate",
            "/cli/mail/bans/migrate/restore",
            "/cli/mail/backup/plan",
            "/cli/mail/backup/set",
        ] {
            assert!(is_mail_manage_surface(p), "M5: {p}");
        }
        for p in [
            "/cli/mail/server/uninstall",
            "/cli/mail/server/upgrade",
            "/cli/mail/domain/remove",
            "/cli/mail/oauth-config",
            "/cli/mail/address/create",
            "/cli/mail/status",
            "/cli/mail/config",
            "/cli/mail-manage",
            "/cli/mail/link/oauth/start",
            "/cli/mail/external/add",
            "/cli/mail/domain/dkim",
            "/cli/mail/domain/dmarc",
        ] {
            assert!(!is_mail_manage_surface(p), "not M5: {p}");
        }
    }

    /// Calendars S2 (CAL6/CAL22): the DAV policy is owner/admin only on
    /// BOTH methods, and the agents-manage-mail toggle never opens it.
    #[test]
    fn dav_policy_route_is_owner_only_never_m5() {
        let p = "/cli/mail/dav";
        assert!(!is_mail_manage_surface(p), "the M5 toggle must not open {p}");
        assert!(is_owner_level_mutation(p));
        assert!(is_mail_owner_surface(p));
        assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin");
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        let agent = mail_manage_authorized(p, false, Some(&principal));
        let body = agent.err().expect("scoped agent must be refused").body;
        assert!(body.contains("owner_only"), "{body}");
        assert!(body.contains(&format!("{CLI_NAME} hostmail calendar")), "names the verb: {body}");
        assert!(
            !body.contains("Let this agent manage hosted mail"),
            "must not promise the toggle: {body}"
        );
        assert!(mail_manage_authorized(p, false, None).is_err(), "Member is refused");
        // GET status and POST enable/disable both dispatch (no 405 / 404).
        let get = dispatch(p, &HashMap::new()).expect("mail route");
        assert_ne!(get.status, "404 Not Found");
        assert_ne!(get.status, "405 Method Not Allowed");
        let post = dispatch_post(p, br#"{"action":"bogus"}"#);
        assert_eq!(post.status, "400 Bad Request", "{}", post.body);
    }

    /// 0.46.6: the read-only Sieve audit is owner/admin only, never the
    /// M5 toggle, never a scoped agent verb, and GET-only.
    #[test]
    fn sieve_audit_route_is_owner_only_get_only() {
        let _g = crate::mail::mail_server_test_lock();
        let p = "/cli/mail/sieve-audit";
        assert!(!is_mail_manage_surface(p), "the M5 toggle must not open {p}");
        assert!(is_owner_level_mutation(p));
        assert!(is_mail_owner_surface(p));
        assert!(!crate::session_token::is_agent_verb(p), "scoped token must NOT reach {p}");
        assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin");
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        let body = mail_manage_authorized(p, false, Some(&principal))
            .err()
            .expect("scoped agent must be refused")
            .body;
        assert!(body.contains("owner_only") && body.contains(&format!("{CLI_NAME} hostmail audit-sieve")), "{body}");
        assert!(mail_manage_authorized(p, false, None).is_err(), "Member is refused");
        let get = dispatch(p, &HashMap::new()).expect("mail route");
        assert_ne!(get.status, "404 Not Found", "{}", get.body);
        // Read-only: no POST form.
        assert_eq!(dispatch_post(p, b"{}").status, "404 Not Found");
    }

    /// MCS3: the linked-calendars switch is owner/admin only on BOTH
    /// methods, the M5 toggle never opens it, an agent passport is denied
    /// by the `/cli/mail/link/` prefix, and the POST round-trips the
    /// setting (temp HOME — never the real ~/.k2).
    #[test]
    fn linked_calendars_switch_is_owner_only_and_round_trips() {
        let p = "/cli/mail/link/calendars";
        assert!(!is_mail_manage_surface(p), "the M5 toggle must not open {p}");
        assert!(is_owner_level_mutation(p));
        assert!(is_mail_owner_surface(p));
        assert!(!crate::session_token::is_agent_verb(p), "scoped token must NOT reach {p}");
        assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin");
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        let body = mail_manage_authorized(p, false, Some(&principal))
            .err()
            .expect("scoped agent must be refused")
            .body;
        assert!(body.contains("owner_only"), "{body}");
        assert!(body.contains(&format!("{CLI_NAME} mail link")), "names the verb: {body}");
        assert!(mail_manage_authorized(p, false, None).is_err(), "Member is refused");

        let _home = k2_core::test_env::TempHome::new();
        let get = dispatch(p, &HashMap::new()).expect("mail route");
        assert_eq!(get.status, "200 OK", "{}", get.body);
        let v: serde_json::Value = serde_json::from_str(&get.body).expect("json");
        assert_eq!(v["enabled"], true, "default on: {v}");
        let off = dispatch_post(p, br#"{"enabled":false}"#);
        assert_eq!(off.status, "200 OK", "{}", off.body);
        let v: serde_json::Value = serde_json::from_str(&off.body).expect("json");
        assert_eq!(v["linkedCalendars"], "off");
        assert_eq!(v["changed"], true);
        assert!(!k2_core::app_settings::load().linked_calendars, "persisted");
        let again = dispatch_post(p, br#"{"enabled":false}"#);
        let v: serde_json::Value = serde_json::from_str(&again.body).expect("json");
        assert_eq!(v["changed"], false, "{v}");
        for bad in [&br#"{}"#[..], br#"{"enabled":"yes"}"#, br#"{"enabled":true,"x":1}"#, b"nope"] {
            let r = dispatch_post(p, bad);
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        }
        let on = dispatch_post(p, br#"{"enabled":true}"#);
        assert_eq!(on.status, "200 OK", "{}", on.body);
        assert!(k2_core::app_settings::load().linked_calendars);
    }

    /// Calendars S4 (Rosson's 0.45.0 rule): groups and calendar sharing
    /// are on the mail-manage surface — owner/admin always, an IT agent
    /// (mail-manage on) too, any other agent refused — and never on the
    /// owner-only classifier. POST-only paths answer 405 on GET.
    #[test]
    fn calendar_sharing_routes_are_mail_manage_not_owner_only() {
        // Reaches the singleton mail_server row: hold the mail lock.
        let _mail = crate::mail::mail_server_test_lock();
        let it_id = uuid::Uuid::new_v4().to_string();
        let plain_id = uuid::Uuid::new_v4().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for (id, mm) in [(&it_id, 1), (&plain_id, 0)] {
                conn.execute(
                    "INSERT INTO projects (id, name, path, mail_manage_enabled) \
                     VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![
                        id,
                        format!("s4-{}", &id[..12]),
                        format!("/tmp/mail-s4-{}-{}", std::process::id(), &id[..12]),
                        mm
                    ],
                )
                .expect("insert project");
            }
        }
        let principal = |id: &str| crate::session_token::HookPrincipal {
            workspace_uuid: id.to_string(),
            agent_address: "agent".to_string(),
        };
        let (it, plain) = (principal(&it_id), principal(&plain_id));
        let paths = [
            "/cli/mail/group",
            "/cli/mail/group/members",
            "/cli/mail/group/delete",
            "/cli/mail/calendar/manage",
            "/cli/mail/calendar/share",
            "/cli/mail/calendar/unshare",
            "/cli/mail/calendar/shares",
            "/cli/mail/calendar/sharing",
        ];
        for p in paths {
            assert!(is_mail_manage_surface(p), "mail-manage surface: {p}");
            assert!(!is_owner_level_mutation(p), "not owner-only: {p}");
            assert!(crate::session_token::is_agent_verb(p), "agent verb (M5 gate): {p}");
            assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin: {p}");
            assert!(mail_manage_authorized(p, false, Some(&it)).is_ok(), "IT agent: {p}");
            let refused = mail_manage_authorized(p, false, Some(&plain))
                .err()
                .unwrap_or_else(|| panic!("a plain agent must be refused on {p}"));
            assert!(refused.body.contains("owner_only"), "{p}: {}", refused.body);
            assert!(mail_manage_authorized(p, false, None).is_err(), "Member: {p}");
            // Every POST path dispatches (bad JSON → 400, never 404).
            if p != "/cli/mail/calendar/shares" {
                let post = dispatch_post(p, b"not json");
                assert_eq!(post.status, "400 Bad Request", "{p}: {}", post.body);
            }
        }
        for p in [
            "/cli/mail/group/delete",
            "/cli/mail/calendar/manage",
            "/cli/mail/calendar/share",
            "/cli/mail/calendar/unshare",
        ] {
            let get = dispatch(p, &HashMap::new()).expect("mail path");
            assert_eq!(get.status, "405 Method Not Allowed", "{p}: {}", get.body);
        }
        // GET reads exist (no 404 / 405).
        for p in [
            "/cli/mail/group",
            "/cli/mail/group/members",
            "/cli/mail/calendar/shares",
            "/cli/mail/calendar/sharing",
        ] {
            let get = dispatch(p, &HashMap::new()).expect("mail path");
            assert_ne!(get.status, "404 Not Found", "{p}");
            assert_ne!(get.status, "405 Method Not Allowed", "{p}");
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        for id in [&it_id, &plain_id] {
            conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![id])
                .expect("cleanup project");
        }
    }

    /// Calendars S6 (CAL6): the Apple profile mints a credential for a
    /// person's mailbox — owner/admin only, POST only, never the M5 toggle,
    /// never an agent verb.
    #[test]
    fn profile_route_is_owner_only_post_only_never_m5() {
        let p = "/cli/mail/profile";
        assert!(is_owner_level_mutation(p));
        assert!(is_mail_owner_surface(p));
        assert!(!is_mail_manage_surface(p), "the M5 toggle must not open {p}");
        assert!(
            !crate::session_token::is_agent_verb(p),
            "a scoped agent token must not reach {p}"
        );
        assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin");
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        let body = mail_manage_authorized(p, false, Some(&principal))
            .err()
            .expect("scoped agent must be refused")
            .body;
        assert!(body.contains("owner_only"), "{body}");
        assert!(body.contains(&format!("{CLI_NAME} hostmail profile")), "names the verb: {body}");
        assert!(
            !body.contains("Let this agent manage hosted mail"),
            "must not promise the toggle: {body}"
        );
        assert!(mail_manage_authorized(p, false, None).is_err(), "Member is refused");
        // GET → 405 (POST only); POST reaches the handler (usage, not 404).
        let get = dispatch(p, &HashMap::new()).expect("mail route");
        assert_eq!(get.status, "405 Method Not Allowed", "{}", get.body);
        let post = dispatch_post(p, br#"{"apple":true}"#);
        assert_eq!(post.status, "400 Bad Request", "{}", post.body);
        let route = crate::routes::route_policy::ROUTES
            .iter()
            .find(|r| r.path == p)
            .expect("ROUTES entry");
        assert_eq!(route.post, Some(crate::routes::route_policy::Floor::Admin));
        assert_eq!(route.get, None, "POST only");
    }

    /// Calendars S1 (CAL6): the Stalwart upgrade is owner/admin only,
    /// POST-only, and the agents-manage-mail toggle never opens it.
    #[test]
    fn server_upgrade_route_is_owner_only_post_only_never_m5() {
        let p = "/cli/mail/server/upgrade";
        assert!(is_owner_level_mutation(p));
        assert!(is_mail_owner_surface(p));
        assert!(!is_mail_manage_surface(p), "the M5 toggle must not open {p}");
        assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin");
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        let body = mail_manage_authorized(p, false, Some(&principal))
            .err()
            .expect("scoped agent must be refused")
            .body;
        assert!(body.contains("owner_only"), "{body}");
        assert!(body.contains(&format!("{CLI_NAME} hostmail upgrade")), "names the verb: {body}");
        assert!(
            !body.contains("Let this agent manage hosted mail"),
            "must not promise the toggle: {body}"
        );
        assert!(mail_manage_authorized(p, false, None).is_err(), "Member is refused");
        assert!(!crate::session_token::is_agent_verb(p), "exact agent DENY");
        let get = dispatch(p, &HashMap::new()).expect("mail route");
        assert_eq!(get.status, "405 Method Not Allowed", "{}", get.body);
        let post = dispatch_post(p, br#"{"bogus":true}"#);
        assert_eq!(post.status, "400 Bad Request", "{}", post.body);
    }

    /// CAL44: `/cli/mail/cert/names` is gated exactly like
    /// `/cli/mail/cert/renew` (owner/admin, or a scoped agent only with
    /// the manage-hosted-mail toggle; Admin floor for logins), serves GET
    /// as a read and POST as the mutation; other methods 405.
    #[test]
    fn cert_names_route_is_gated_like_cert_renew() {
        // Reaches the singleton mail_server row: hold the mail lock.
        let _mail = crate::mail::mail_server_test_lock();
        // `/cli/mail/cert/owner` (the owner command) has the same gate.
        for p in ["/cli/mail/cert/names", "/cli/mail/cert/owner", "/cli/mail/outbound"] {
            cert_route_is_gated_like_cert_renew(p);
        }
    }

    fn cert_route_is_gated_like_cert_renew(p: &str) {
        let renew = "/cli/mail/cert/renew";
        assert_eq!(is_mail_manage_surface(p), is_mail_manage_surface(renew));
        assert_eq!(is_mail_owner_surface(p), is_mail_owner_surface(renew));
        assert_eq!(is_owner_level_mutation(p), is_owner_level_mutation(renew));
        assert!(is_mail_manage_surface(p) && is_mail_owner_surface(p));
        assert!(mail_manage_authorized(p, true, None).is_ok(), "owner/admin");
        assert!(mail_manage_authorized(p, false, None).is_err(), "Member is refused");
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        let agent = mail_manage_authorized(p, false, Some(&principal));
        let body = agent.err().expect("toggle off → refused").body;
        assert!(body.contains("owner_only"), "{body}");
        let row = crate::routes::route_policy::lookup(p).expect("classified");
        let renew_row = crate::routes::route_policy::lookup(renew).expect("classified");
        assert_eq!(row.post, renew_row.post, "same POST floor as cert/renew");
        assert_eq!(row.get, renew_row.post, "GET floor = the same Admin floor");
        assert!(crate::routes::route_policy::post_allowed(p));
        assert!(
            !crate::routes::route_policy::get_refused(p, ""),
            "GET is a read, not refused"
        );
        // GET dispatches to the read; POST validates the body first.
        let get = dispatch(p, &HashMap::new()).expect("mail route");
        assert_ne!(get.status, "404 Not Found");
        assert_ne!(get.status, "405 Method Not Allowed");
        let post = dispatch_post(p, br#"{"action":"wipe"}"#);
        assert_eq!(post.status, "400 Bad Request", "{}", post.body);
    }

    #[test]
    fn owner_only_manage_response_names_settings_row() {
        let r = owner_only_manage_response_for(Some("/home/k2/ai/partii"), "ws-1");
        assert_eq!(r.status, "403 Forbidden");
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], "owner_only");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("ask your human"), "got {hint}");
        assert!(
            hint.contains("Let this agent manage hosted mail"),
            "flag-off hint must name the Settings row: {hint}"
        );
        // 0.46.1: it names the workspace whose toggle was checked.
        assert!(hint.contains(&format!("{PRODUCT_NAME} checked workspace 'partii' (/home/k2/ai/partii)")), "{hint}");
        assert_eq!(v["error"]["workspace"]["name"], "partii", "{v}");
        assert_eq!(v["error"]["workspace"]["path"], "/home/k2/ai/partii", "{v}");
        assert_eq!(v["error"]["workspace"]["id"], "ws-1", "{v}");

        let r = owner_only_manage_response_for(None, "ws-gone");
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("(ws-gone) is not registered"), "{hint}");
        assert!(v["error"]["workspace"]["path"].is_null(), "{v}");
    }

    #[test]
    fn credential_and_policy_verbs_open_to_it_agents_only_and_never_for_their_own_mailbox() {
        // Two workspaces: an IT agent's (mail-manage on) and a plain one.
        let it_id = uuid::Uuid::new_v4().to_string();
        let plain_id = uuid::Uuid::new_v4().to_string();
        let short = &it_id[..12];
        let domain = format!("gate-{short}.example");
        let own_addr = format!("it-bot@{domain}");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for (id, mm) in [(&it_id, 1), (&plain_id, 0)] {
                conn.execute(
                    "INSERT INTO projects (id, name, path, mail_manage_enabled) \
                     VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![
                        id,
                        format!("gate-{}", &id[..12]),
                        format!("/tmp/mail-gate-{}-{}", std::process::id(), &id[..12]),
                        mm
                    ],
                )
                .expect("insert project");
            }
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
                 owner_project_id, status, created_at) VALUES (?1, ?2, 'dom-gate', 'acc-gate', \
                 ?3, 'active', 100)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), own_addr, it_id],
            )
            .expect("seed own mailbox");
        }
        let principal = |id: &str| crate::session_token::HookPrincipal {
            workspace_uuid: id.to_string(),
            agent_address: "agent".to_string(),
        };
        let it = principal(&it_id);
        let plain = principal(&plain_id);

        let verbs = [
            "/cli/mail/app-password",
            "/cli/mail/address/password",
            "/cli/mail/credentials/keep",
            "/cli/mail/address/person",
            "/cli/mail/approvals/approve",
            "/cli/mail/approvals/deny",
            "/cli/mail/config/set",
        ];
        for path in verbs {
            assert!(is_mail_manage_surface(path), "M5: {path}");
            assert!(
                mail_manage_authorized(path, false, Some(&it)).is_ok(),
                "IT agent passes the gate on {path}"
            );
            let refused = mail_manage_authorized(path, false, Some(&plain))
                .err()
                .unwrap_or_else(|| panic!("non-IT agent must be refused on {path}"));
            assert!(refused.body.contains("owner_only"), "{path}: {}", refused.body);
            assert!(mail_manage_authorized(path, true, None).is_ok(), "owner: {path}");
        }

        // Through the dispatcher, the IT agent's OWN mailbox is refused
        // with the self-elevation hint.
        for (path, body) in [
            ("/cli/mail/app-password", format!(r#"{{"address":"{own_addr}"}}"#)),
            ("/cli/mail/address/password", format!(r#"{{"address":"{own_addr}"}}"#)),
            ("/cli/mail/credentials/keep", format!(r#"{{"address":"{own_addr}"}}"#)),
            ("/cli/mail/address/person", format!(r#"{{"address":"{own_addr}","person":true}}"#)),
        ] {
            let r = crate::caller_workspace::with_request_principal(Some(it.clone()), || {
                dispatch_post(path, body.as_bytes())
            });
            assert_eq!(r.status, "403 Forbidden", "{path}: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
            assert_eq!(v["error"]["code"], "owner_only", "{path}: {}", r.body);
            assert!(
                v["error"]["hint"].as_str().unwrap().contains("can't loosen mail rules on its own sends"),
                "{path}: {}",
                r.body
            );
        }
        for path in ["/cli/mail/credentials/keep", "/cli/mail/address/person"] {
            let get = dispatch(path, &HashMap::new()).expect("mail path");
            assert_eq!(get.status, "405 Method Not Allowed", "{path}: {}", get.body);
        }

        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM mail_addresses WHERE address = ?1", rusqlite::params![own_addr])
            .expect("cleanup address");
        for id in [&it_id, &plain_id] {
            conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![id])
                .expect("cleanup project");
        }
    }

    #[test]
    fn mail_manage_authorized_admin_and_flag_split() {
        let p = crate::session_token::HookPrincipal {
            workspace_uuid: "no-such-ws".to_string(),
            agent_address: "agent".to_string(),
        };
        assert!(mail_manage_authorized("/cli/mail/send", false, Some(&p)).is_ok());
        assert!(mail_manage_authorized("/cli/mail/server/enable", true, None).is_ok());
        assert!(mail_manage_authorized("/cli/mail/server/uninstall", true, None).is_ok());
        let m5 = mail_manage_authorized("/cli/mail/server/disable", false, Some(&p));
        assert!(m5.is_err(), "unknown principal path must fail closed");
        let body = m5.err().unwrap().body;
        assert!(body.contains("owner_only"), "{body}");
        assert!(
            body.contains("Let this agent manage hosted mail"),
            "M5 flag-off names Settings: {body}"
        );
        let m6 = mail_manage_authorized("/cli/mail/server/uninstall", false, Some(&p));
        assert!(m6.is_err());
        let body = m6.err().unwrap().body;
        assert!(body.contains("owner_only"), "{body}");
        assert!(
            !body.contains("Let this agent manage hosted mail"),
            "M6 must not promise the toggle: {body}"
        );
        assert!(
            body.contains("uninstall") || body.contains("hostmail uninstall"),
            "C33 leftover M6 names the verb: {body}"
        );
        let member_m5 = mail_manage_authorized("/cli/mail/domain/list", false, None);
        assert!(member_m5.is_err());
        let pw = mail_manage_authorized("/cli/mail/address/password", false, Some(&p));
        assert!(pw.is_err(), "M5 off password rotate is owner_only");
        assert!(
            mail_manage_authorized("/cli/mail/address/password", true, None).is_ok(),
            "owner/admin rotates IMAP/SMTP password"
        );
        assert!(
            !is_owner_level_mutation("/cli/mail/address/password"),
            "password rotate is mail_manage, not leftover M6"
        );
        assert!(!is_mail_manage_surface("/cli/mail/address/create"));
        let caf = mail_manage_authorized("/cli/mail/catchall", false, Some(&p));
        assert!(caf.is_err(), "M5 off catchall is owner_only");
        assert!(
            mail_manage_authorized("/cli/mail/alias", true, None).is_ok(),
            "owner/admin alias"
        );
        assert!(!is_owner_level_mutation("/cli/mail/forward"));
        assert!(
            !is_owner_level_mutation("/cli/mail/ooo")
                && !is_owner_level_mutation("/cli/mail/footer"),
            "ooo/footer are mail_manage, not leftover M6"
        );
        let ooo_off = mail_manage_authorized("/cli/mail/ooo", false, Some(&p));
        assert!(ooo_off.is_err(), "M5 off ooo is owner_only");
        assert!(
            mail_manage_authorized("/cli/mail/ooo", true, None).is_ok(),
            "owner/admin sets OOO"
        );
        let footer_off = mail_manage_authorized("/cli/mail/footer", false, Some(&p));
        assert!(footer_off.is_err(), "M5 off footer is owner_only");
        let ap = mail_manage_authorized("/cli/mail/app-password", false, Some(&p));
        assert!(ap.is_err(), "M5 off app-password is owner_only");
        assert!(
            mail_manage_authorized("/cli/mail/app-password", true, None).is_ok(),
            "owner/admin lists/adds app passwords"
        );
        assert!(
            mail_manage_authorized("/cli/mail/app-password/revoke", true, None).is_ok(),
            "owner/admin revokes app passwords"
        );
        assert!(
            !is_owner_level_mutation("/cli/mail/app-password"),
            "app-password is mail_manage, not leftover M6"
        );
        assert!(!is_owner_level_mutation("/cli/mail/app-password/revoke"));
        let dkim_off = mail_manage_authorized("/cli/mail/dkim", false, Some(&p));
        assert!(dkim_off.is_err(), "M5 off dkim is owner_only");
        assert!(
            mail_manage_authorized("/cli/mail/dkim", true, None).is_ok(),
            "owner/admin dkim"
        );
        assert!(
            mail_manage_authorized("/cli/mail/dmarc/report-to", true, None).is_ok()
        );
        assert!(!is_owner_level_mutation("/cli/mail/dkim"));
        assert!(!is_owner_level_mutation("/cli/mail/dmarc"));
        let ptr_off = mail_manage_authorized("/cli/mail/ptr", false, Some(&p));
        assert!(ptr_off.is_err(), "M5 off ptr is owner_only");
        assert!(
            mail_manage_authorized("/cli/mail/ptr", true, None).is_ok(),
            "owner/admin ptr show"
        );
        assert!(
            mail_manage_authorized("/cli/mail/ptr/set", true, None).is_ok(),
            "owner/admin ptr set"
        );
        assert!(!is_owner_level_mutation("/cli/mail/ptr"));
        assert!(!is_owner_level_mutation("/cli/mail/ptr/set"));
    }

    /// GET on every POST-only mutation answers an explicit 405 through
    /// the read dispatch chain (feedback_post_only_route_guards), the
    /// POST dispatcher 404s unknown paths, and non-mail paths are not
    /// claimed.
    #[test]
    fn mail_mutations_405_on_get_and_post_404_unknown() {
        // Reaches the singleton mail_server row: hold the mail lock.
        let _mail = crate::mail::mail_server_test_lock();
        let params = HashMap::new();
        for route in [
            "/cli/mail/server/enable",
            "/cli/mail/server/disable",
            "/cli/mail/server/uninstall",
            "/cli/mail/config/set",
            "/cli/mail/domain/add",
            "/cli/mail/domain/remove",
            "/cli/mail/domain/check",
            "/cli/mail/address/create",
            "/cli/mail/address/delete",
            "/cli/mail/address/password",
            "/cli/mail/send",
            "/cli/mail/reply",
            "/cli/mail/approvals/approve",
            "/cli/mail/approvals/deny",
            "/cli/mail/external/add",
            "/cli/mail/external/remove",
            "/cli/mail/link/oauth/start",
            "/cli/mail/oauth-config/set",
            "/cli/mail/oauth-config/clear",
            "/cli/mail/access/grant",
            "/cli/mail/access/revoke",
            "/cli/mail/access/set-primary",
            "/cli/mail/access/set-level",
            "/cli/mail/access/set-manage",
            "/cli/mail/move",
            "/cli/mail/flag",
            "/cli/mail/archive",
            "/cli/mail/delete",
            "/cli/mail/folder/create",
            "/cli/mail/folder/rename",
            "/cli/mail/draft",
            "/cli/mail/import",
            "/cli/mail/cert/renew",
            "/cli/mail/server/rotate-admin",
            "/cli/mail/alias/remove",
            "/cli/mail/forward/add",
            "/cli/mail/forward/rm",
            "/cli/mail/forward/unset",
            "/cli/mail/ooo/unset",
            "/cli/mail/footer/unset",
            "/cli/mail/list/delete",
            "/cli/mail/spam/train",
            "/cli/mail/spam/allow",
            "/cli/mail/spam/block",
            "/cli/mail/spam/quarantine/release",
            "/cli/mail/spam/quarantine/discard",
            "/cli/mail/queue/retry",
            "/cli/mail/queue/drop",
            "/cli/mail/acl/revoke",
            "/cli/mail/ptr/set",
            "/cli/mail/bans/clear",
            "/cli/mail/allowlist/add",
            "/cli/mail/allowlist/remove",
            "/cli/mail/bans/migrate/restore",
        ] {
            let resp = dispatch(route, &params).expect("route claimed by GET chain");
            assert_eq!(resp.status, "405 Method Not Allowed", "route={route}");
            assert!(resp.body.contains("POST required"), "body={}", resp.body);
        }
        // GET /cli/mail/ptr is show (not 405). Do not call the live
        // handler here — it dials what-is-my-ip; coverage lives in
        // mail::ptr unit tests with FakeEnv.
        assert!(
            is_mail_manage_surface("/cli/mail/ptr")
                && is_mail_manage_surface("/cli/mail/ptr/set"),
            "ptr paths are M5 exact"
        );
        let ptr_set = dispatch_post("/cli/mail/ptr/set", b"{}");
        assert_ne!(
            ptr_set.status, "404 Not Found",
            "POST /cli/mail/ptr/set must be wired"
        );
        assert_eq!(
            ptr_set.status, "400 Bad Request",
            "missing hostname is usage (before network): {}",
            ptr_set.body
        );
        // Bans/allowlist/migrate exact M5 + POST wired (no live Stalwart).
        for p in [
            "/cli/mail/bans",
            "/cli/mail/bans/clear",
            "/cli/mail/allowlist",
            "/cli/mail/allowlist/add",
            "/cli/mail/allowlist/remove",
            "/cli/mail/bans/migrate",
            "/cli/mail/bans/migrate/restore",
        ] {
            assert!(is_mail_manage_surface(p), "bans M5: {p}");
        }
        let bans_clear = dispatch_post("/cli/mail/bans/clear", b"{}");
        assert_ne!(
            bans_clear.status, "404 Not Found",
            "POST /cli/mail/bans/clear must be wired"
        );
        assert_eq!(
            bans_clear.status, "400 Bad Request",
            "missing ip is usage (before network): {}",
            bans_clear.body
        );
        let migrate_restore_get =
            dispatch("/cli/mail/bans/migrate/restore", &params).expect("claimed");
        assert_eq!(
            migrate_restore_get.status, "405 Method Not Allowed",
            "GET restore must 405"
        );
        let quota_get = dispatch("/cli/mail/quota", &params).expect("quota GET claimed");
        assert_ne!(
            quota_get.status, "405 Method Not Allowed",
            "GET /cli/mail/quota is the engine read, not POST-only: {}",
            quota_get.body
        );
        assert_eq!(quota_get.status, "400 Bad Request", "{}", quota_get.body);
        let quota_post = dispatch_post("/cli/mail/quota", b"{}");
        assert_ne!(
            quota_post.status, "404 Not Found",
            "quota POST must be wired"
        );
        assert_eq!(quota_post.status, "400 Bad Request", "{}", quota_post.body);
        let catchall_get = dispatch("/cli/mail/catchall", &params).expect("catchall GET claimed");
        assert_ne!(
            catchall_get.status, "405 Method Not Allowed",
            "GET /cli/mail/catchall is show, not POST-only: {}",
            catchall_get.body
        );
        assert_eq!(
            catchall_get.status, "400 Bad Request",
            "{}",
            catchall_get.body
        );
        let alias_get = dispatch("/cli/mail/alias", &params).expect("alias GET claimed");
        assert_ne!(
            alias_get.status, "405 Method Not Allowed",
            "GET /cli/mail/alias is list: {}",
            alias_get.body
        );
        let forward_get = dispatch("/cli/mail/forward", &params).expect("forward GET claimed");
        assert_ne!(
            forward_get.status, "405 Method Not Allowed",
            "GET /cli/mail/forward is show: {}",
            forward_get.body
        );
        for post_path in [
            "/cli/mail/catchall",
            "/cli/mail/alias",
            "/cli/mail/alias/remove",
            "/cli/mail/forward",
            "/cli/mail/forward/add",
            "/cli/mail/forward/rm",
            "/cli/mail/forward/unset",
        ] {
            let r = dispatch_post(post_path, b"{}");
            assert_ne!(r.status, "404 Not Found", "{post_path} POST must be wired");
            assert_ne!(
                r.status, "405 Method Not Allowed",
                "{post_path} POST is allowed"
            );
        }
        assert!(!is_owner_level_mutation("/cli/mail/catchall"));
        assert!(!is_owner_level_mutation("/cli/mail/alias"));
        assert!(!is_owner_level_mutation("/cli/mail/forward"));
        assert!(!is_owner_level_mutation("/cli/mail/alias/remove"));
        assert!(!is_owner_level_mutation("/cli/mail/forward/unset"));
        let ooo_get = dispatch("/cli/mail/ooo", &params).expect("ooo GET claimed");
        assert_ne!(
            ooo_get.status, "405 Method Not Allowed",
            "GET /cli/mail/ooo is show, not POST-only: {}",
            ooo_get.body
        );
        assert_eq!(ooo_get.status, "400 Bad Request", "{}", ooo_get.body);
        let ooo_post = dispatch_post("/cli/mail/ooo", b"{}");
        assert_ne!(ooo_post.status, "404 Not Found", "ooo POST must be wired");
        assert_eq!(ooo_post.status, "400 Bad Request", "{}", ooo_post.body);
        let footer_get = dispatch("/cli/mail/footer", &params).expect("footer GET claimed");
        assert_ne!(
            footer_get.status, "405 Method Not Allowed",
            "GET /cli/mail/footer is show: {}",
            footer_get.body
        );
        let footer_post = dispatch_post("/cli/mail/footer", b"{}");
        assert_ne!(
            footer_post.status, "404 Not Found",
            "footer POST must be wired"
        );
        assert_eq!(
            footer_post.status, "400 Bad Request",
            "{}",
            footer_post.body
        );
        for route in [
            "/cli/mail/list",
            "/cli/mail/list/members",
            "/cli/mail/spam/quarantine",
            "/cli/mail/queue",
            "/cli/mail/acl",
            "/cli/mail/autoconfig",
        ] {
            let get = dispatch(route, &params).expect("N16 show/list GET claimed");
            assert_ne!(
                get.status, "405 Method Not Allowed",
                "GET {route} is dual show/list, not POST-only: {}",
                get.body
            );
            assert_ne!(get.status, "404 Not Found", "GET {route} must be wired");
        }
        for (route, body) in [
            ("/cli/mail/list", br#"{}"#.as_slice()),
            ("/cli/mail/list/members", br#"{}"#),
            ("/cli/mail/list/delete", br#"{}"#),
            ("/cli/mail/spam/train", br#"{}"#),
            ("/cli/mail/spam/allow", br#"{}"#),
            ("/cli/mail/spam/block", br#"{}"#),
            ("/cli/mail/spam/quarantine/release", br#"{}"#),
            ("/cli/mail/spam/quarantine/discard", br#"{}"#),
            ("/cli/mail/queue/retry", br#"{}"#),
            ("/cli/mail/queue/drop", br#"{}"#),
            ("/cli/mail/acl", br#"{}"#),
            ("/cli/mail/acl/revoke", br#"{}"#),
            ("/cli/mail/autoconfig", br#"{}"#),
        ] {
            let post = dispatch_post(route, body);
            assert_ne!(
                post.status, "404 Not Found",
                "N16 POST {route} must be wired"
            );
        }
        assert!(
            is_mail_manage_surface("/cli/mail/acl") && !is_owner_level_mutation("/cli/mail/acl"),
            "ACL is mail_manage, not /cli/mail/access/"
        );
        assert!(
            !is_mail_manage_surface("/cli/mail/access/acl")
                && is_owner_level_mutation("/cli/mail/access/grant"),
            "do not hang ACL under /cli/mail/access/"
        );
        let ap_get = dispatch("/cli/mail/app-password", &params).expect("app-password GET claimed");
        assert_ne!(
            ap_get.status, "405 Method Not Allowed",
            "GET /cli/mail/app-password is list, not POST-only: {}",
            ap_get.body
        );
        assert_eq!(ap_get.status, "400 Bad Request", "{}", ap_get.body);
        let ap_post = dispatch_post("/cli/mail/app-password", b"{}");
        assert_ne!(
            ap_post.status, "404 Not Found",
            "app-password POST must be wired"
        );
        assert_eq!(ap_post.status, "400 Bad Request", "{}", ap_post.body);
        let ap_revoke_get =
            dispatch("/cli/mail/app-password/revoke", &params).expect("revoke GET claimed");
        assert_eq!(
            ap_revoke_get.status, "405 Method Not Allowed",
            "GET /cli/mail/app-password/revoke is POST-only: {}",
            ap_revoke_get.body
        );
        let ap_revoke_post = dispatch_post("/cli/mail/app-password/revoke", b"{}");
        assert_ne!(
            ap_revoke_post.status, "404 Not Found",
            "app-password/revoke POST must be wired"
        );
        assert_eq!(
            ap_revoke_post.status, "400 Bad Request",
            "{}",
            ap_revoke_post.body
        );
        let dkim_get = dispatch("/cli/mail/dkim", &params).expect("dkim GET claimed");
        assert_ne!(
            dkim_get.status, "405 Method Not Allowed",
            "GET /cli/mail/dkim is show, not POST-only: {}",
            dkim_get.body
        );
        assert_eq!(dkim_get.status, "400 Bad Request", "{}", dkim_get.body);
        let dmarc_get = dispatch("/cli/mail/dmarc", &params).expect("dmarc GET claimed");
        assert_ne!(dmarc_get.status, "405 Method Not Allowed", "{}", dmarc_get.body);
        assert_eq!(dmarc_get.status, "400 Bad Request", "{}", dmarc_get.body);
        for mutator in [
            "/cli/mail/dkim/rotate",
            "/cli/mail/dkim/retire",
            "/cli/mail/dmarc/report-to",
        ] {
            let resp = dispatch(mutator, &params).expect("claimed");
            assert_eq!(resp.status, "405 Method Not Allowed", "GET {mutator}");
        }
        let dkim_post = dispatch_post("/cli/mail/dkim", b"{}");
        assert_ne!(dkim_post.status, "404 Not Found", "dkim POST must be wired");
        assert_eq!(dkim_post.status, "400 Bad Request", "{}", dkim_post.body);
        let dkim_rotate = dispatch_post("/cli/mail/dkim/rotate", b"{}");
        assert_ne!(dkim_rotate.status, "404 Not Found");
        let dkim_retire = dispatch_post("/cli/mail/dkim/retire", b"{}");
        assert_ne!(dkim_retire.status, "404 Not Found");
        let dmarc_post = dispatch_post("/cli/mail/dmarc", b"{}");
        assert_ne!(dmarc_post.status, "404 Not Found");
        assert_eq!(
            dispatch_post("/cli/mail/unknown", b"{}").status,
            "404 Not Found"
        );
        let renew = dispatch_post("/cli/mail/cert/renew", b"{}");
        assert_ne!(renew.status, "404 Not Found", "cert/renew must be wired");
        assert_ne!(renew.status, "501 Not Implemented", "{}", renew.body);
        assert!(
            !renew.body.contains("alreadyEnabled"),
            "renew is not enable: {}",
            renew.body
        );
        let rotate = dispatch_post("/cli/mail/server/rotate-admin", b"{}");
        assert_ne!(rotate.status, "404 Not Found", "rotate-admin must be wired");
        assert_ne!(rotate.status, "501 Not Implemented", "{}", rotate.body);
        assert!(
            !rotate.body.contains("alreadyEnabled"),
            "rotate-admin is not enable no-op: {}",
            rotate.body
        );
        assert_eq!(
            dispatch("/cli/mail/unknown", &params)
                .expect("prefix claimed")
                .status,
            "404 Not Found"
        );
        assert!(
            dispatch("/cli/feedback/list", &params).is_none(),
            "not our prefix"
        );
        assert!(
            dispatch("/cli/mailbox", &params).is_none(),
            "no bare-prefix match"
        );
    }

    /// Every route in the partition map answers its REAL contract —
    /// as of S6 nothing 501s any more.
    #[test]
    fn reserved_routes_501_and_real_routes_answer() {
        // Reaches the singleton mail_server row: hold the mail lock.
        let _mail = crate::mail::mail_server_test_lock();
        let params = HashMap::new();
        // S6 — config + doctor are REAL: the GETs answer 200 (config =
        // effective configuration; doctor = latest persisted run or
        // null), config/set validates its body (`{}` = usage 400), and
        // the doctor POST validates + stops at the platform gate on a
        // Mac (never a probe from the example page). Deep behavior is
        // owned by routes_server/mail::config/mail::doctor tests.
        for route in ["/cli/mail/config", "/cli/mail/doctor"] {
            let resp = dispatch(route, &params).expect("claimed");
            assert_eq!(resp.status, "200 OK", "route={route}: {}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["ok"], true, "route={route}");
        }
        let resp = dispatch_post("/cli/mail/config/set", b"{}");
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["error"]["code"], "usage");
        let resp = dispatch_post("/cli/mail/doctor", b"not json");
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        if !cfg!(target_os = "linux") {
            let resp = dispatch_post("/cli/mail/doctor", b"{}");
            assert_eq!(resp.status, "409 Conflict", "{}", resp.body);
            assert!(resp.body.contains("unsupported"), "{}", resp.body);
        }
        let resp = dispatch("/cli/mail/status", &params).expect("claimed");
        assert_eq!(resp.status, "200 OK", "status is REAL from day one");

        // S2 — the domain family is REAL: reads answer through the
        // shim (list 200; show without a domain = usage 400), and the
        // mutations validate their bodies (`{}` = usage 400) instead
        // of 501-ing. Deep behavior is owned by routes_domains tests.
        let resp = dispatch("/cli/mail/domain/list", &params).expect("claimed");
        assert_eq!(resp.status, "200 OK");
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["ok"], true);
        let resp = dispatch("/cli/mail/domain/show", &params).expect("claimed");
        assert_eq!(resp.status, "400 Bad Request");
        for route in [
            "/cli/mail/domain/add",
            "/cli/mail/domain/remove",
            "/cli/mail/domain/check",
        ] {
            let resp = dispatch_post(route, b"{}");
            assert_eq!(resp.status, "400 Bad Request", "route={route}");
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["error"]["code"], "usage", "route={route}");
        }

        // S3 — the address family is REAL: the list read validates its
        // params through the shim (missing project = usage 400; the
        // owner table answers 200), and the mutations validate their
        // bodies (`{}` = usage 400) instead of 501-ing. Deep behavior
        // is owned by routes_addresses/mail::addresses tests.
        let resp = dispatch("/cli/mail/address/list", &params).expect("claimed");
        assert_eq!(resp.status, "400 Bad Request");
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["error"]["code"], "usage");
        let all_params: HashMap<String, String> =
            HashMap::from([("all".to_string(), "true".to_string())]);
        let resp = dispatch("/cli/mail/address/list", &all_params).expect("claimed");
        assert_eq!(resp.status, "200 OK");
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["ok"], true);
        for route in [
            "/cli/mail/address/create",
            "/cli/mail/address/delete",
            "/cli/mail/address/password",
        ] {
            let resp = dispatch_post(route, b"{}");
            assert_eq!(resp.status, "400 Bad Request", "route={route}");
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["error"]["code"], "usage", "route={route}");
        }

        // S1 — preflight is REAL.
        let resp = dispatch("/cli/mail/preflight", &params).expect("claimed");
        assert_eq!(resp.status, "200 OK", "preflight is REAL as of S1");

        // S5 — the send family is REAL: reads validate their params
        // through the shim (outbox without a project = usage 400; the
        // owner approvals queue answers 200 — its owner gate lives in
        // the dispatcher clause), and the mutations validate their
        // bodies (`{}` = usage 400) instead of 501-ing. Deep behavior
        // is owned by routes_send/mail::send tests.
        let resp = dispatch("/cli/mail/outbox", &params).expect("claimed");
        assert_eq!(resp.status, "400 Bad Request");
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["error"]["code"], "usage");
        let resp = dispatch("/cli/mail/approvals/list", &params).expect("claimed");
        assert_eq!(resp.status, "200 OK");
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["ok"], true);
        for route in [
            "/cli/mail/send",
            "/cli/mail/reply",
            "/cli/mail/forward-message",
            "/cli/mail/outbox/cancel",
            "/cli/mail/approvals/approve",
            "/cli/mail/approvals/deny",
        ] {
            let resp = dispatch_post(route, b"{}");
            assert_eq!(
                resp.status, "400 Bad Request",
                "route={route}: {}",
                resp.body
            );
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["error"]["code"], "usage", "route={route}");
        }

        // S4 — the read family is REAL: every route validates its
        // params through the shim (missing project/id = usage 400)
        // instead of 501-ing. Deep behavior is owned by
        // routes_messages/mail::messages tests.
        for route in [
            "/cli/mail/messages",
            "/cli/mail/read",
            "/cli/mail/attachments",
            "/cli/mail/wait",
        ] {
            let resp = dispatch(route, &params).expect("claimed");
            assert_eq!(resp.status, "400 Bad Request", "route={route}");
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["error"]["code"], "usage", "route={route}");
        }

        // S9/S11 — the external + access families are REAL: the unified
        // inbox catalog answers 200 through the shim (its owner gate for
        // the no-project view lives in the dispatcher clause), and the
        // mutations + draft validate their bodies (`{}` = usage 400)
        // instead of 501-ing. Deep behavior is owned by
        // routes_external/routes_access/mail::access tests.
        let resp = dispatch("/cli/mail/inboxes", &params).expect("claimed");
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["ok"], true);
        for route in [
            "/cli/mail/external/add",
            "/cli/mail/external/remove",
            "/cli/mail/link/oauth/start",
            "/cli/mail/oauth-config/set",
            "/cli/mail/oauth-config/clear",
            "/cli/mail/access/grant",
            "/cli/mail/access/revoke",
            "/cli/mail/access/set-primary",
            "/cli/mail/access/set-level",
            "/cli/mail/access/set-manage",
            "/cli/mail/move",
            "/cli/mail/flag",
            "/cli/mail/archive",
            "/cli/mail/delete",
            "/cli/mail/folder/create",
            "/cli/mail/folder/rename",
            "/cli/mail/draft",
        ] {
            let resp = dispatch_post(route, b"{}");
            assert_eq!(
                resp.status, "400 Bad Request",
                "route={route}: {}",
                resp.body
            );
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["error"]["code"], "usage", "route={route}");
        }
        // 0081: folder/list is a GET; missing project = usage 400.
        let resp = dispatch("/cli/mail/folder/list", &params).expect("claimed");
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["error"]["code"], "usage");
    }

    /// The S1-real server mutations answer through their handlers (no
    /// 404/501): enable validates its body, disable/uninstall answer
    /// the structured not-installed conflict on an empty table.
    /// (Deeper behavior is tested in mail::routes_server.)
    #[test]
    fn s1_server_mutations_are_wired_to_real_handlers() {
        let _g = crate::mail::mail_server_test_lock();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM mail_server WHERE id = 1", []);
        }
        let resp = dispatch_post("/cli/mail/server/enable", b"{}");
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        for route in ["/cli/mail/server/disable", "/cli/mail/server/uninstall"] {
            let resp = dispatch_post(route, b"{}");
            assert_eq!(resp.status, "409 Conflict", "route={route}: {}", resp.body);
            assert!(resp.body.contains("not_installed"), "{}", resp.body);
        }
        let rotate = dispatch_post("/cli/mail/server/rotate-admin", b"{}");
        assert_eq!(rotate.status, "409 Conflict", "{}", rotate.body);
        assert!(
            rotate.body.contains("not_ready")
                || rotate.body.contains("unsupported")
                || rotate.body.contains("not installed"),
            "{}",
            rotate.body
        );
        assert!(
            !rotate.body.contains("alreadyEnabled"),
            "rotate-admin is not enable: {}",
            rotate.body
        );
    }

    /// The owner-or-admin classification the dispatcher arm relies on.
    #[test]
    fn owner_level_mutation_classification() {
        for owner_path in [
            "/cli/mail/server/enable",
            "/cli/mail/server/disable",
            "/cli/mail/server/rotate-admin",
            "/cli/mail/server/uninstall",
            "/cli/mail/server/upgrade",
            "/cli/mail/config/set",
            "/cli/mail/domain/add",
            "/cli/mail/domain/remove",
            "/cli/mail/domain/check",
            "/cli/mail/approvals/approve",
            "/cli/mail/approvals/deny",
            // S9: connecting an external account = owner surface.
            // S11: the access-management surface = owner surface.
            "/cli/mail/external/add",
            "/cli/mail/external/remove",
            // O4: beginning an OAuth link is owner surface.
            "/cli/mail/link/oauth/start",
            "/cli/mail/oauth-config/set",
            "/cli/mail/oauth-config/clear",
            "/cli/mail/access/grant",
            "/cli/mail/access/revoke",
            "/cli/mail/access/set-primary",
            "/cli/mail/access/set-level",
            // 0081: setting the manage/delete caps is owner surface.
            "/cli/mail/access/set-manage",
            // The doctor RUN (POST; the GET read never reaches the
            // classifier).
            "/cli/mail/doctor",
        ] {
            assert!(is_owner_level_mutation(owner_path), "{owner_path}");
        }
        for agent_path in [
            "/cli/mail/address/create",
            "/cli/mail/address/delete",
            "/cli/mail/address/password",
            "/cli/mail/send",
            "/cli/mail/reply",
            // S9: drafting into the bound external inbox is the AGENT
            // verb — workspace token, ownership-masked handler-side.
            "/cli/mail/draft",
            // 0081: the management/delete action verbs are AGENT verbs
            // (workspace token; can_manage/can_delete gated in-handler).
            "/cli/mail/move",
            "/cli/mail/flag",
            "/cli/mail/archive",
            "/cli/mail/delete",
            "/cli/mail/folder/create",
            "/cli/mail/folder/rename",
        ] {
            assert!(!is_owner_level_mutation(agent_path), "{agent_path}");
        }
    }
}

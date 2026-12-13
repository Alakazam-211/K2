//! Daemon-side handlers for `/cli/settings/{get,update,reset}` —
//! Phase 2 Unit 7a.
//!
//! Owns the read/write surface for `~/.k2/settings.json` so the
//! Tauri thin client (and any K2 Connect / Mobile Companion future
//! client) talks to a single writer instead of racing with an
//! in-process Tauri copy. The actual JSON shape + tmp+rename writer
//! lives in `k2_core::app_settings`; these handlers translate
//! between HTTP and the typed `AppSettings`.
//!
//! # F3 close
//!
//! Pre-Unit-7a, `commands/settings.rs::settings_update` invalidated
//! companion sessions in Tauri's in-process `STATE` — which is empty
//! after Unit 1 moved the companion runtime to the daemon. The call
//! was a no-op and rotated credentials left live tokens valid until
//! their TTL expired.
//!
//! `app_settings::update()` now runs the comparison + invalidation
//! itself, in the same process as the live companion `STATE`. The
//! handler below just hands `partial` off to that single critical
//! section.

use crate::cli_response::CliResponse;

/// Settings keys that grant REMOTE ACCESS to this daemon — the federation
/// master switch, the remote-instruct delivery consent, and (0.40.43 1c)
/// the public `/v1` API switch. Writes touching any of these require the
/// owner-or-admin tier (federation-toggle audit finding #4): with only
/// `token_ok` on `/cli/settings/update`, a Member connect-user could POST
/// `{"federationEnabled":true}` and open the cross-server surface the
/// renderer only HID from them — and `{"apiEnabled":true}` would open the
/// whole external `/v1` surface the same way. Keys are the camelCase wire
/// names (`AppSettings` is `rename_all = "camelCase"` with no aliases, so
/// no other spelling reaches the struct fields).
const REMOTE_ACCESS_KEYS: &[&str] = &[
    "federationEnabled",
    "allowRemoteInstruct",
    "apiEnabled",
    "dnsManageEnabled",
    // C1 (0.40.45) — agents-may-create-connections app master.
    "agentsCanCreateConnections",
    // Remote Session Layer 0 — master switch for remote shell sessions.
    "remoteSessionsEnabled",
    // Hosted web client Layer 0 — master switch for browser data-plane
    // access (PRD §6.7). Owner/admin only: a Member must not flip the
    // browser door on/off for the whole daemon.
    "webClientEnabled",
    // PRD connect-login-edge-only S1 — who may password-login over the
    // public tunnel (edge|any|off). Owner/admin only: a Member must not
    // reopen the public login surface.
    "connectLoginIngress",
    // PRD boot-status-ghost §2.3 — what strangers see on `/boot-status`
    // (compat|ghost). Owner/admin only, like the login ingress beside it.
    "bootStatusPublic",
    // 0.44.4 (noun-tiers A3): the global agent mail-send default is an
    // agent permission switch like DNS/connections above — Admin floor.
    "mailAgentSend",
    // 0.46.11: the zone a person's "13:00" means on this server, for
    // reminders and mail check windows. Admin floor (vs-live W12).
    "ownerTimezone",
    // "Get beta updates" (Settings → General → Advanced): which update feed
    // this server's daemon and its desktop app read. Owner or Admin, as
    // starting an update is; an agent asks with a card.
    "betaUpdates",
    // 0.46.11: the Org Chart (prd-org-chart-v1 §4): the switch and its
    // night times. Owner or Admin; a Member login sees them read-only.
    "orgChart",
    "orgChartNight",
    // MCS3: calendars on linked inboxes, the same switch as
    // `k2 mail link calendars on|off` (Admin floor there too).
    "linkedCalendars",
    // MCS4 security fix: the Email Link OAuth apps. Which client id mints
    // every new Google / Microsoft link, and which Microsoft authority
    // (tenant) it signs in against, are the same Admin-floor settings as
    // `POST /cli/mail/oauth-config/set` (`k2 mail oauth-config set`). A
    // Member login must not swap the app (or point Microsoft sign-in at
    // another tenant) through a plain settings write.
    "mailOauthGmailClientId",
    "mailOauthMicrosoftClientId",
    "mailOauthMicrosoftTenant",
    // prd-daemon-activity-and-thread-working-v1 Q2 — keep K2's hooks in
    // the daemon user's agent CLI configs. Same floor as
    // `POST /cli/hooks/install` (Admin): it rewrites those files.
    "agentHooks",
    // Settings → Tickets (0.45.4): the brief/assignee rules agents are
    // held to and the default assignee. Same floor as
    // `POST /cli/tickets/settings` (Admin).
    "tickets",
    // 0.46.1 Thread push previews: the server-wide switch that lets message
    // text ride pushes (through K2's relay and Apple/Google). A Member must
    // not turn previews on (or off) for everyone's phones.
    "pushMessagePreviews",
    // Settings → Cores → Multiplayer (prd-multiplayer-cores-settings-v1
    // §2.2, MC-2): which multiplayer cores are on for everyone on this box.
    // Owner or Admin; agents never reach this route (`token_ok`), and no
    // `/cli/docs/*` route writes it.
    "multiplayerCores",
    // Voice rooms §3.3: how many rooms this server hosts (0–10). Owner or
    // Admin; read-only for Members.
    "voiceRoomsCount",
    // 0.46.13: the server's default model per harness, which every agent
    // K2 launches starts on. Owner or Admin.
    "defaultModels",
    // 0.46.20: keys whose effect reaches the whole server. Owner or Admin.
    // Whether closing the server's own window stops it.
    "keepDaemonOnQuit",
    // The mail defaults: the same values `POST /cli/mail/config/set`
    // (Admin) writes.
    "mailAddressCap",
    "mailQuotaBytes",
    "mailQuotaMessages",
    // Keep awake: the same setting `POST /cli/power/keep-awake` (Admin)
    // writes.
    "keepAwake",
    // Waking the computer for heartbeats.
    "wakeScheduler",
    // The background Claude sign-in refresh on the server.
    "claudeAuthAutoRefresh",
    // The timer's settings (shown or hidden, time zone, memo), stored once
    // for everyone.
    "timer",
    // The domain new agent mail addresses are made on.
    "mailDefaultDomain",
];

/// Keys inside an object setting that need the Owner or Admin role, as
/// `(outer, inner)`. A client sends the whole outer object when a person
/// changes a sibling (the terminal font sends every `terminal` field), so
/// one of these is refused only when the write would change its value.
const ADMIN_NESTED_KEYS: &[(&str, &str)] = &[
    // k2-ptyd: whether new agent sessions keep running through updates and
    // restarts, for everyone on the server.
    ("terminal", "ptyd"),
];

/// The first [`ADMIN_NESTED_KEYS`] entry this partial would change, as
/// `outer.inner`. A value missing from the stored settings reads as `""`
/// (`terminal.ptyd` is not written while unset).
fn admin_nested_change(partial: &serde_json::Value) -> Option<String> {
    let stored = serde_json::to_value(k2_core::app_settings::load()).unwrap_or(serde_json::Value::Null);
    ADMIN_NESTED_KEYS.iter().find_map(|(outer, inner)| {
        let sent = partial.get(*outer)?.get(*inner)?;
        let empty = serde_json::Value::String(String::new());
        let now = stored.get(*outer).and_then(|o| o.get(*inner)).unwrap_or(&empty);
        (sent != now).then(|| format!("{outer}.{inner}"))
    })
}

/// The Admin-floor keys (tests).
#[cfg(test)]
pub(crate) fn remote_access_keys_for_test() -> &'static [&'static str] {
    REMOTE_ACCESS_KEYS
}

/// The Org Chart's mirrors after a settings write: the switch, the owner's
/// zone and the night times. A flip of the switch recomposes every
/// workspace's AGENTS.md (its block follows the switch) in the background
/// and is audited.
fn sync_org_chart(s: &k2_core::app_settings::AppSettings, was_on: bool, actor: &str) {
    k2_core::org_chart::sync_from_settings(s);
    if s.org_chart != was_on {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            "org_chart.switch",
            &actor,
            if s.org_chart { "on" } else { "off" },
            "-",
            "-",
            "cli",
        ));
        let rev = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::org_chart::store::revision(&conn).unwrap_or(0)
        };
        crate::org_chart::changed(rev);
        let _ = std::thread::Builder::new().name("org-chart-agents-md".into()).spawn(|| {
            k2_core::workspace::skill_regen::sync_org_chart_teaching_everywhere();
        });
    }
}

/// LM5 (prd-lan-mode-toggle-tls-docs-v1 §11) — keys only the Owner may
/// write: what the daemon listens on and advertises (`listenLan`, and the
/// LAN-mode `lanScope` / `lanAdvertise` names, gated before they exist),
/// air-gap, the push gateway and the companion block. An Admin or Member
/// login touching any of them gets an atomic 403 with nothing written.
/// Agent passports never reach `/cli/settings/*` (`token_ok` refuses them).
const OWNER_ONLY_KEYS: &[&str] = &[
    "listenLan",
    "lanScope",
    "lanAdvertise",
    "airgap",
    "pushGatewayUrl",
    "pushGatewayToken",
    // Which hosts the control endpoints are reached at: on, each one's k5
    // twin is tried when its k2 host fails to connect
    // (`k2_core::control_hosts`). Owner only, as the push gateway is.
    "controlHostFallback",
    // prd-e2e-push-v1 §4a: encrypted pushes on/off for every phone (and
    // the instant rollback). Same switch as `k2 push e2e`.
    "pushE2E",
    "companion",
    // K2 compute nodes preview (CN30): lets agents run programs on paired
    // machines once grants exist, so only the Owner turns it on.
    "computePreview",
    // One usage record per token (prd-usage-single-source-v1): on by
    // default from 0.47.5; off = the old path.
    "usageSingleRecord",
    // Antigravity usage (research-antigravity-usage-v1): whether this
    // server runs the person's `agy usage` for limits (on by default) and
    // reads agy's local history for tokens (off by default). Owner only;
    // an agent asks with a card (`usage.antigravity-*`).
    "usageAntigravityLimits",
    "usageAntigravityTokens",
    // Agent names in Activity Monitor: changes the file every new Claude
    // Code session is launched from (a hard link under ~/.k2/bin/agents).
    "agentProcessNames",
    // CI on K2 Compute preview (0.46.10 ships it dark): rosters, lanes,
    // seats, signer pairing, lane secrets, `k2 ci`. Owner only.
    "ciPreview",
    // Voice rooms previews (prd-k2-voice-rooms-v1, vs-live §3): the K2
    // Admin Space and rooms, and voice through the tunnel. Owner only.
    "voiceRoomsPreview",
    "voiceTunnelPreview",
    // People and channels on Home (prd-home-people-channels-v1 §14.5): it
    // also brings the K5 Space up. Owner only.
    "homeChat",
    // Phone pushes for Home chat and its message text (prd-home-chat-pushes-v1
    // §7). Owner only.
    "homeChatPush",
    "homeChatPushPreviews",
    // Link previews (prd-link-previews-v1): whether this server fetches
    // pages to build link cards. Owner only, on by default.
    "linkPreviews",
    // Board files preview (prd-board-tab-v1). Dogfood only: it doesn't turn on
    // for customers until held edits survive a restart.
    "boardFilePreview",
    // Video in voice rooms preview: camera tiles and screen share in the
    // desktop app's call panel. The daemon only stores it. Owner only.
    "videoRoomsPreview",
    // How compute auto-placement ranks nodes (prd-compute-auto-placement-v1
    // CP-A18): `k2 compute placement v1|v2`, the owner's switch.
    "computePlacement",
    // Permission cards (Beta, prd-agent-settings-cards-v1 §2.1): the global
    // switch that lets agents ask people for setting changes.
    "permissionCards",
    // 0.46.11: the mark of the one-time "on by default" pass (an Admin
    // clearing it would let the next boot turn an owner's off back on).
    "permissionCardsDefaultApplied",
    // 0.46.16: who agents' permission cards go to (Settings → Access →
    // Permission Cards → Who agents ask). Owners only.
    "permissionApprovers",
    // Permission card tiers (prd-permission-card-tiers-v1 §3.1): the
    // server's general-tier switch, and the tiers switch (on by default
    // from 0.46.20) with the mark of its one-time pass.
    "generalCards",
    "cardTiers",
    "cardTiersDefaultApplied",
    // Cards for one person (`--for`, `--person`): a preview, default off.
    "cardForPreview",
    // Garden access lists (prd-garden-access-v1 G0): always on from 0.46.3
    // (`app_settings::update` refuses false); still Owner-only to send.
    "gardenAccess",
    // Apps (beta) (prd-k2-app-runtime-v1 AR28): the App runtime switch.
    // `appsPreview` is its 0.46.2-and-older name (an old client may still
    // send it; `app_settings::update` maps it to `apps`).
    "apps",
    "appsPreview",
    // The unwalled process engine: App code as the daemon's user, no wall.
    "appsProcessEngine",
    // The automatic App box prep through the root helper (0.46.3).
    "appsAutoPrepare",
    // The App engine heal at boot through the root helper (0.46.4, R5).
    "appsEngineHeal",
    // Clone permissions (prd-clone-carries-threads-and-vault-v1 CL22): the
    // master switch for cloning agents to people's personal computers.
    "allowClonePersonalComputers",
    // The setup checklist (prd-setup-checklist-v1): shown in the app only
    // once the owner turns it on. Off by default until it is polished.
    "setupChecklist",
    // Kessel at first run (prd-setup-checklist-v1 §10): the offer, the Chief of
    // Staff row and the Kessel routes. Off by default until it is polished.
    "kesselFirstRun",
    // 0.46.6: the K2 Connect account server address. It decides where
    // k2.dev account passwords and refresh tokens are sent.
    "connectDbUrl",
    // 0.46.17 (kit v0.23.0): "Save every change immediately" for live docs
    // (Settings → Cores → Multiplayer): grouped saves off. Owner only; it
    // takes effect after a restart.
    "docsSaveImmediately",
    // 0.46.20: "Let other brands' apps sign in" (`cross_brand_clients`).
    // Owner only; on also needs the desktop confirm (its own check).
    "crossBrandClients",
    // 0.47.2 M1 (dark): two-step sign-in for Connect logins
    // (`connect_mfa`). Owner only.
    "connectMfa",
    // The owner's old display name (legacy since 0.46.0): it still names
    // the owner in Tickets "Waiting on me" matching and the owner-account
    // prompt's pre-select, so only the Owner sets it.
    "ownerDisplayName",
];

/// The owner's setup switches an Admin may turn ON, never off (Settings →
/// Getting started, plan-getting-started-settings-v1): the one, narrow
/// exception to [`OWNER_ONLY_KEYS`] for an Admin. Only the value `true`
/// passes; `false`, anything else, or any other Owner-only key beside them
/// is the usual atomic 403. The write names the Admin (`by`).
const ADMIN_MAY_TURN_ON: &[&str] = &["setupChecklist", "kesselFirstRun"];

/// `key` is one of [`ADMIN_MAY_TURN_ON`], sent as `true` by an Admin.
fn admin_turns_on(actor: SettingsActor, key: &str, partial: &serde_json::Value) -> bool {
    actor == SettingsActor::Admin && ADMIN_MAY_TURN_ON.contains(&key) && partial.get(key) == Some(&serde_json::Value::Bool(true))
}

/// One Access Audit line for each setup switch this write flipped, naming
/// who (`by`): `first-run-switch`, `setupChecklist on`.
fn audit_setup_switches(was: (bool, bool), now: &k2_core::app_settings::AppSettings, by: &str) {
    for (key, before, after) in [("setupChecklist", was.0, now.setup_checklist), ("kesselFirstRun", was.1, now.kessel_first_run)] {
        if before != after {
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                "first-run-switch",
                by,
                format!("{key} {}", if after { "on" } else { "off" }),
                "-",
                "-",
                "cli",
            ));
        }
    }
}

/// Who is writing settings, resolved by the dispatcher from the request
/// credential: the owner token or an Owner login, an Admin login, or any
/// other accepted login (Member).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsActor {
    Member,
    Admin,
    Owner,
}

impl SettingsActor {
    /// Resolve from the effective auth query — the same resolvers the
    /// route gates use (`owner_role_identity`, `token_is_owner_or_admin`).
    pub fn from_query(query: &str, owner_token: &str) -> Self {
        if crate::routes::http::owner_role_identity(query, owner_token).is_some() {
            SettingsActor::Owner
        } else if crate::routes::http::token_is_owner_or_admin(query, owner_token) {
            SettingsActor::Admin
        } else {
            SettingsActor::Member
        }
    }

    fn can_manage(self) -> bool {
        !matches!(self, SettingsActor::Member)
    }

    /// The Access Audit `user` for a settings write (the resolvers carry no
    /// username).
    fn audit_user(self) -> &'static str {
        match self {
            SettingsActor::Owner => "owner",
            SettingsActor::Admin => "admin",
            SettingsActor::Member => "member",
        }
    }
}

/// Sync the persisted `permissionCards` setting into the gate
/// (prd-agent-settings-cards-v1 §2.1, §2.3). When the effective global
/// switch changes (the env force-on wins either way), the flip is
/// published: see [`permission_cards_flipped`]. Returns whether it flipped.
/// The one sync point for every writer: settings update and reset (and the
/// `k2 permission beta` verb, which writes the same setting).
pub(crate) fn sync_permission_cards(on: bool, by: &str) -> bool {
    let before = k2_core::permission::gate::server_on();
    k2_core::permission::gate::set_server_switch(on);
    let after = k2_core::permission::gate::server_on();
    if before == after {
        return false;
    }
    permission_cards_flipped(after, by);
    true
}

/// The global switch flipped (PRD §2.1, vs-live C8): one `permission-switch`
/// Access Audit line, and a settings frame (`sync:settings` with
/// `permissionCards`) so every connected client re-reads `/boot-status`,
/// where `permission-cards-v1` appears or goes. Headless: the daemon does
/// it, whichever client (or none) is attached.
pub(crate) fn permission_cards_flipped(on: bool, by: &str) {
    // §2.5: turning the server switch off closes every open request, with
    // one turn each (daemon-side, so it works headless).
    if !on {
        crate::permission::answer::close_for_switch_off(None);
    }
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        k2_core::permission::audit_event::SWITCH,
        by,
        format!("server {}", if on { "on" } else { "off" }),
        "-",
        "-",
        "cli",
    ));
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncSettings,
        serde_json::json!({
            "permissionCards": on,
            "feature": k2_core::permission::FEATURE_KEY,
            "rehandshake": true,
        }),
    );
    // The agents' teaching follows the switch (§11.4, lane C): every
    // workspace's `k2-permissions` skill is written (both switches on) or
    // removed, and its AGENTS.md pointer recomposed. Off its own thread: a
    // flip recomposes every workspace, and the settings write answers now.
    std::thread::spawn(|| {
        let n = k2_core::workspace::skill_regen::sync_permission_teaching_everywhere();
        k2_core::log_debug!("[permission-cards] teaching synced in {n} workspace(s)");
    });
}

/// Sync `gardenAccess` into the process (prd-garden-access-v1 G0). From
/// 0.46.3 the setting is always true (`app_settings` refuses `false`), so
/// on a running daemon this never flips: boot already turned it on
/// (`garden_access::boot`). It stays for settings update/reset and for the
/// tests that drive the retired path; a flip runs [`garden_access_flipped`].
/// Returns whether it flipped.
pub(crate) fn sync_garden_access(on: bool, by: &str) -> bool {
    use k2_core::zen::garden_access as ga;
    let before = ga::set_switch(on);
    if before == on {
        return false;
    }
    crate::garden_access::mark_switch(on);
    garden_access_flipped(on, by);
    true
}

/// Garden access turned on in this process: an install's first boot
/// (`garden_access::boot`), or a test. On runs the G4 pass now; a pass
/// error is logged and audited (the pass is add-only, so a later run is
/// safe). Off happens only in tests of the retired path.
pub(crate) fn garden_access_flipped(on: bool, by: &str) {
    use k2_core::zen::garden_access as ga;
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        ga::AUDIT_SWITCH_EVENT,
        by,
        format!("ok {}", if on { "on" } else { "off" }),
        "-",
        "-",
        "cli",
    ));
    if on {
        let files = k2_core::zen::ZenFiles::local();
        if files.is_set_up() {
            match ga::pass::run(&files, chrono::Utc::now().timestamp()) {
                Ok(r) => k2_core::log_debug!(
                    "[garden-access] pass: {} Garden(s), {} listed, {} made, {} imported",
                    r.gardens,
                    r.listed,
                    r.made,
                    r.imported
                ),
                Err(e) => {
                    k2_core::log_debug!("[garden-access] pass failed: {e}");
                    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                        ga::AUDIT_PASS_EVENT,
                        "migration",
                        format!("error {e}"),
                        "-",
                        "-",
                        "cli",
                    ));
                }
            }
        }
        // G18 (A4): the old path's waiting Keep-as-mine cards and open
        // keep-mine / proposal-approve requests close ("No longer needed").
        let closed = crate::zen_garden_cards::void_on_switch_on();
        k2_core::log_debug!("[garden-access] switch on: {closed} old card(s) and request(s) closed");
    }
    // G0 (A6): every workspace's k2-zen skill follows the switch now
    // (headless; the next compose would keep the old body, same version).
    let rewritten = k2_core::workspace::skill_regen::refresh_zen_skill_everywhere();
    k2_core::log_debug!("[garden-access] k2-zen skill rewritten in {rewritten} workspace(s)");
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncSettings,
        serde_json::json!({ "gardenAccess": on }),
    );
}

fn forbidden(msg: String) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": msg }).to_string(),
    }
}

/// A Member writing an Owner-or-Admin key: 403 with nothing written. The
/// `error` text is as before; `code` and `key` say which rule and key.
fn admin_required(key: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "error": format!("updating \"{key}\" requires the Owner or Admin role"),
            "code": "admin_required",
            "key": key,
        })
        .to_string(),
    }
}

/// Settings keys that hold a credential and are shown only to the owner
/// daemon token (prd-thread-push-notifications-v1 TP4). The push gateway
/// token is the FLEET-WIDE shared bearer: before this, any Member login
/// (and any agent reading settings over its socket) could read it and
/// spend every server's push budget.
const SECRET_KEYS: &[&str] = &["pushGatewayToken"];

/// Remove credentials from a serialized `AppSettings` object for anyone
/// but the owner daemon token (TP4): each [`SECRET_KEYS`] value becomes
/// `null`, and `pushGatewayUrl` loses any `user:pass@` part. A key that
/// is absent or already `null` is left alone.
pub fn redact_settings_value(v: &mut serde_json::Value) {
    let Some(obj) = v.as_object_mut() else {
        return;
    };
    for key in SECRET_KEYS {
        if let Some(slot) = obj.get_mut(*key) {
            if !slot.is_null() {
                *slot = serde_json::Value::Null;
            }
        }
    }
    if let Some(serde_json::Value::String(url)) = obj.get_mut("pushGatewayUrl") {
        *url = strip_url_userinfo(url);
    }
    // The legacy Companion server's ngrok token and argon2 password hash.
    // They are plain `String`s, so the key is removed rather than nulled: an
    // owner login that posts the settings back leaves them out, and the deep
    // merge keeps the stored values.
    if let Some(companion) = obj.get_mut("companion").and_then(|c| c.as_object_mut()) {
        for key in COMPANION_SECRET_KEYS {
            // An empty value holds nothing to hide; keep it so answers
            // without a stored credential are unchanged.
            if companion.get(*key).is_some_and(|v| v.as_str() != Some("")) {
                companion.remove(*key);
            }
        }
    }
}

/// Credential keys inside `companion` that only the owner daemon token sees.
const COMPANION_SECRET_KEYS: &[&str] = &["ngrokAuthToken", "passwordHash"];

/// `https://user:pass@host/x` → `https://host/x`. Anything without a
/// `scheme://…@` authority is returned as is.
fn strip_url_userinfo(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}{}", &url[..scheme_end + 3], &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// Apply [`redact_settings_value`] to a settings route's JSON response
/// unless `reveal` (the caller holds the owner daemon token). Error
/// bodies and non-JSON bodies pass through unchanged.
pub fn redact_settings_response(resp: CliResponse, reveal: bool) -> CliResponse {
    if reveal || resp.status != "200 OK" {
        return resp;
    }
    match serde_json::from_str::<serde_json::Value>(&resp.body) {
        Ok(mut v) => {
            redact_settings_value(&mut v);
            CliResponse { body: v.to_string(), ..resp }
        }
        Err(_) => resp,
    }
}

/// Handler for `GET /cli/settings/get` for every caller EXCEPT the owner
/// daemon token: the `AppSettings` JSON with credentials redacted (TP4).
/// This is what `crate::cli::dispatch` serves, so a Connect login of any
/// role and an agent on its socket never see the push gateway token. The
/// dispatcher serves [`handle_settings_get_unredacted`] to the owner token.
pub fn handle_settings_get() -> CliResponse {
    redact_settings_response(handle_settings_get_unredacted(), false)
}

/// The full `AppSettings` JSON (the shape Tauri's `settings_get` used to
/// produce). Only the dispatcher's owner-token arm may serve this.
pub fn handle_settings_get_unredacted() -> CliResponse {
    let settings = k2_core::app_settings::load();
    match serde_json::to_string(&settings) {
        Ok(body) => CliResponse::ok_json(body),
        Err(e) => CliResponse::bad_request(format!("serialize settings: {e}")),
    }
}

/// Handler for `POST /cli/settings/update`.
///
/// Body: a JSON object of partial settings to deep-merge into the
/// current state. Accepts the camelCase shape the renderer already
/// sends to Tauri's `settings_update` so a single payload format
/// covers the proxy path AND any future direct-daemon callers.
///
/// On success returns the full post-merge `AppSettings`. F3-close
/// runs inside `app_settings::update()` — when companion-affecting
/// fields differ from disk, every live companion session is
/// invalidated before this handler returns.
///
/// `actor` is the dispatcher-resolved [`SettingsActor`]. When the partial
/// touches ANY [`OWNER_ONLY_KEYS`] entry and the actor is not the Owner,
/// or ANY [`REMOTE_ACCESS_KEYS`] entry and the actor is a Member, the
/// WHOLE request is rejected 403 with nothing written — atomic, so a
/// mixed gated+ungated payload can never half-apply and leave the caller
/// guessing which keys landed. Other settings keys keep the pre-existing
/// any-authenticated-user behavior.
pub fn handle_settings_update(body: &[u8], actor: SettingsActor) -> CliResponse {
    handle_settings_update_as(body, actor, actor.audit_user())
}

/// [`handle_settings_update`] with the actor's label for the audit (MC-9):
/// the dispatcher passes `routes::http::actor_label` (`owner-token`,
/// `user:anna`), so a multiplayer core switch names the person.
pub fn handle_settings_update_as(body: &[u8], actor: SettingsActor, by: &str) -> CliResponse {
    let mut partial: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    if !partial.is_object() {
        return CliResponse::bad_request(
            "expected JSON object at top level (got non-object)".to_string(),
        );
    }
    // Owner decree: "Only Admin and Owner can enable federation." Gate on
    // key PRESENCE (not value) — a Member force-disabling the owner's
    // federation is the same class of unauthorized remote-access write.
    // Owner-linked accounts decide who IS the owner for notifications, so
    // they change only through `POST /cli/owner/accounts` (owner daemon
    // token), never through a settings write of any role.
    if partial.get("ownerAccounts").is_some() {
        return forbidden(
            "\"ownerAccounts\" changes only through POST /cli/owner/accounts with the owner token"
                .to_string(),
        );
    }
    // The owner's person colour changes only through POST
    // /cli/people/color (#RRGGBB-validated, re-broadcasts presence).
    if partial.get("ownerColor").is_some() {
        return forbidden("\"ownerColor\" changes only through POST /cli/people/color".to_string());
    }
    // The one-time ownerDisplayName carry-over flag is daemon-owned.
    if partial.get("ownerAccountPrompt").is_some() {
        return forbidden("\"ownerAccountPrompt\" changes only through POST /cli/owner/account-prompt/dismiss".to_string());
    }
    if partial.get("ownerDisplayNameCarried").is_some() {
        return forbidden("\"ownerDisplayNameCarried\" is set by the daemon only".to_string());
    }
    // Where saved LLM logins live: the flip seals or writes back every
    // login first, so it goes through its own route (Owner or Admin,
    // audited), never a plain settings write.
    if partial.get(k2_core::llm_accounts::slots::SETTING_KEY).is_some() {
        return forbidden(format!(
            "\"{}\" changes only through POST /cli/llm/accounts/storage/set (Owner or Admin)",
            k2_core::llm_accounts::slots::SETTING_KEY
        ));
    }
    // Postal (Beta): the switch and who accepts friends change only through
    // their own route, the owner's, which also syncs the running daemon.
    if let Some(k) = ["postalEnabled", "postalAdminsMayAccept"].iter().find(|k| partial.get(**k).is_some()) {
        return forbidden(format!("\"{k}\" changes only through POST /cli/postal/settings (the Owner)"));
    }
    // New k5 command (Beta): a flip re-points the `k2` and `k5` commands,
    // so it goes through its own route (Owner only), never a plain write.
    if partial.get(crate::cli_beta_routes::SETTING_KEY).is_some() {
        return forbidden(format!(
            "\"{}\" changes only through POST {} (Owner only)",
            crate::cli_beta_routes::SETTING_KEY,
            crate::cli_beta_routes::PATH
        ));
    }
    // Where the k5 program is the default (brand k5), the mark of its
    // one-time pass is the boot's alone: clearing it would let the next
    // boot turn an owner's switch back to the script on again.
    if k2_core::app_settings::K5_CLI_BETA_DEFAULT && partial.get(k2_core::app_settings::K5_CLI_DEFAULT_KEY).is_some() {
        return forbidden(format!(
            "\"{}\" is set only by the boot; the switch changes through POST {} (Owner only)",
            k2_core::app_settings::K5_CLI_DEFAULT_KEY,
            crate::cli_beta_routes::PATH
        ));
    }
    // SOC 2 report card (§1.4): compliance is off by default and only the
    // Owner turns it on or off, through its own audited route; never a plain
    // settings write, of any role, the owner token included.
    if partial.get("compliance").is_some() {
        return forbidden(format!(
            "\"compliance\" changes only through POST {} (the Owner)",
            crate::compliance_routes::ROUTE_SETTINGS
        ));
    }
    // The K5 Admin Agent server switch (prd-k5-admin-agent-v3 C-10.1): not
    // a setting, for any role, either way; nothing is written.
    if let Some(k) = k2_core::app_settings::ADMIN_AGENTS_KEYS.iter().find(|k| partial.get(**k).is_some()) {
        return forbidden(format!("\"{k}\" changes only through POST {} (the Owner, with this computer's owner check)", crate::admin_agent::routes::BETA));
    }
    if actor != SettingsActor::Owner {
        if let Some(gated) = OWNER_ONLY_KEYS.iter().find(|k| partial.get(**k).is_some() && !admin_turns_on(actor, **k, &partial)) {
            if actor == SettingsActor::Admin && ADMIN_MAY_TURN_ON.contains(gated) {
                return forbidden(format!("an Admin may only turn \"{gated}\" on; anything else requires the Owner role"));
            }
            return forbidden(format!("updating \"{gated}\" requires the Owner role"));
        }
    }
    if !actor.can_manage() {
        let gated = REMOTE_ACCESS_KEYS
            .iter()
            .find(|k| partial.get(**k).is_some())
            .map(|k| k.to_string())
            .or_else(|| admin_nested_change(&partial));
        if let Some(gated) = gated {
            return admin_required(&gated);
        }
    }
    // TODO grant announce — if partial flips dnsManageEnabled false→true,
    // best-effort append a one-line DNS-manage capability note (daemon
    // agent follow-up). Same hook as per-workspace `/cli/dns-manage`.
    // 0.46.11: a typo here would quietly make every "13:00" mean box time.
    if let Some(tz) = partial.get("ownerTimezone").and_then(|v| v.as_str()) {
        if !tz.trim().is_empty() && tz.trim().parse::<chrono_tz::Tz>().is_err() {
            return CliResponse::bad_request(format!(
                "\"{tz}\" is not an IANA time zone (for example America/Denver)"
            ));
        }
    }
    // The Org Chart's night: three HH:MM in order within 22:00–07:00.
    if let Some(n) = partial.get("orgChartNight") {
        let cur = k2_core::app_settings::load().org_chart_night;
        let pick = |k: &str, d: &str| n.get(k).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| d.to_string());
        if !n.is_object() {
            return CliResponse::bad_request("orgChartNight is {runAt, lastCallAt, dayStartsAt} (HH:MM)");
        }
        if let Err(e) = k2_core::org_chart::day::NightTimes::parse(
            &pick("runAt", &cur.run_at),
            &pick("lastCallAt", &cur.last_call_at),
            &n.get("dayStartsAt").or_else(|| n.get("editionAt")).and_then(|v| v.as_str()).map(str::to_string).unwrap_or_else(|| cur.day_starts_at.clone()),
        ) {
            return CliResponse::bad_request(e);
        }
    }
    if let Some(v) = partial.get("orgChart") {
        if !v.is_boolean() {
            return CliResponse::bad_request("orgChart is true or false");
        }
    }
    // Kit v0.23.0: the owner's "Save every change immediately" for live docs.
    if let Some(v) = partial.get("docsSaveImmediately") {
        if !v.is_boolean() {
            return CliResponse::bad_request("docsSaveImmediately is true or false");
        }
    }
    // 0.46.20: on needs the desktop confirm; the confirm key is never kept.
    let cross_brand_was = k2_core::app_settings::load().cross_brand_clients;
    if let Err(r) = crate::cross_brand_clients::check_write(&mut partial, cross_brand_was, by) {
        return r;
    }
    if let Some(r) = crate::update_routes::beta_updates_write_refusal(&partial, crate::boot_status::install_kind()) {
        return r;
    }
    let channel_was = partial.get(k2_core::update_channel::SETTING_KEY).is_some().then(crate::update_routes::update_channel);
    let org_chart_was = k2_core::org_chart::enabled();
    let agent_hooks_touched = partial.get("agentHooks").is_some();
    let cores_touched = partial.get(k2_core::docs_cores::SETTING_KEY).is_some();
    let voice_touched = ["voiceRoomsPreview", "voiceRoomsCount", "homeChat", "homeChatPush", "homeChatPushPreviews"].iter().any(|k| partial.get(*k).is_some());
    let checklist_touched = partial.get("setupChecklist").is_some() || partial.get("kesselFirstRun").is_some();
    let setup_was = checklist_touched.then(|| {
        let s = k2_core::app_settings::load();
        (s.setup_checklist, s.kessel_first_run)
    });
    match k2_core::app_settings::update(partial) {
        Ok(merged) => {
            if let Some(was) = setup_was {
                audit_setup_switches(was, &merged, by);
            }
            crate::cross_brand_clients::after_write(cross_brand_was, merged.cross_brand_clients, by);
            // "Get beta updates" changed which feed is read: the other feed's
            // latest-known version is forgotten, and the change is audited.
            if let Some(was) = channel_was {
                let now = crate::update_routes::update_channel();
                if now != was {
                    crate::update_routes::channel_changed();
                    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                        "update.channel",
                        by,
                        now.as_wire(),
                        "-",
                        "-",
                        "cli",
                    ));
                }
            }
            // Sync the federation master switch into the running process so the
            // /cli/federation/* gate flips immediately (no restart) when the K2
            // Connect toggle changes it. Env-var force-on still wins in enabled().
            k2_core::federation::set_enabled(merged.federation_enabled);
            k2_core::compute::set_enabled(merged.compute_preview);
            crate::usage_store::set_single_record(merged.usage_single_record);
            crate::subscription_usage::agy::setting_changed(merged.usage_antigravity_limits);
            k2_core::token_usage::agy::set_enabled(merged.usage_antigravity_tokens);
            k2_core::terminal::agent_process_name::set_enabled(merged.agent_process_names);
            k2_core::compute::set_ci_enabled(merged.ci_preview);
            k2_core::compute::set_placement_policy(placement_policy_of(&merged.compute_placement));
            // Voice rooms: the previews' mirrors; a preview or count change
            // is planned by the next sweep (now, debounced).
            k2_core::voice_preview::set_enabled(merged.voice_rooms_preview);
            k2_core::home_chat::set_enabled(merged.home_chat);
            k2_core::home_chat::set_push_enabled(merged.home_chat_push);
            k2_core::home_chat::set_push_previews(merged.home_chat_push_previews);
            k2_core::board_preview::set_enabled(merged.board_file_preview);
            sync_org_chart(&merged, org_chart_was, actor.audit_user());
            k2_core::voice_rooms::set_tunnel_enabled(merged.voice_tunnel_preview);
            if voice_touched {
                k2_core::tool_hook::kick_reconcile();
                // Lane C: the occupancy follower looks again now.
                crate::voice::occupancy::kick();
            }
            sync_permission_cards(merged.permission_cards, actor.audit_user());
            crate::card_tiers::sync(merged.card_tiers, merged.general_cards, actor.audit_user());
            k2_core::permission::gate::set_card_for_switch(merged.card_for_preview);
            sync_garden_access(merged.garden_access, actor.audit_user());
            // The compliance scheduler follows the settings (a no-op here:
            // this route never changes `compliance`).
            crate::compliance_routes::settings_changed(&merged.compliance);
            k2_core::deploy::set_enabled(merged.apps);
            k2_core::deploy::set_process_engine(merged.apps_process_engine);
            let auto_was = k2_core::deploy::auto_prepare_enabled();
            k2_core::deploy::set_auto_prepare(merged.apps_auto_prepare);
            k2_core::deploy::set_engine_heal(merged.apps_engine_heal);
            // Turned on: the automatic box prep runs now, not tomorrow.
            if !auto_was && k2_core::deploy::auto_prepare_enabled() {
                crate::apps::auto_prepare::wake();
            }
            // The process engine turned off: what runs unwalled stops now,
            // not at the next restart.
            crate::apps::supervisor::spawn_stop_unwalled_if_off("owner");
            // 0.40.43 (1c): same deal for the public /v1 API switch — sync the
            // runtime mirror so misc_routes::api_enabled() (checked PER REQUEST
            // by the dispatcher's /v1 arm) flips the surface live, with no
            // restart and no confirm+reboot dialog. K2_API force-on still wins.
            k2_core::app_settings::set_api_enabled(merged.api_enabled);
            k2_core::airgap::set_setting_enabled(merged.airgap);
            k2_core::listen::set_setting_lan(merged.listen_lan);
            // Q2: an `agentHooks` flip installs or removes K2's hook entries
            // now, not at the next 10-minute self-heal pass.
            if agent_hooks_touched {
                crate::hook_install::request_run(crate::hook_install::Trigger::Setting);
            }
            // Settings → Cores → Multiplayer (§6): the mirror, then a core
            // turned off closes its live sessions (written back first), the
            // audit names `by`, and every client hears of it. The answer
            // waits for all of it.
            let cores_report = crate::docs::cores::sync_multiplayer_cores(&merged.multiplayer_cores, by);
            // The setup checklist's `enabled` (or its Kessel part) changed for
            // everyone.
            if checklist_touched {
                crate::first_run_routes::emit_changed(None);
            }
            // Local-window live-sync (v1): renderer listens on `sync:settings`.
            k2_core::agent_hooks::emit(
                k2_core::agent_hooks::HookEvent::SyncSettings,
                serde_json::Value::Null,
            );
            settings_answer(&merged, (cores_touched || !cores_report.is_empty()).then_some(&cores_report))
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Handler for `POST /cli/settings/reset`.
///
/// Restores `AppSettings::default()`, clears the macOS-Keychain
/// companion password hash, and invalidates every live companion
/// session — matching the pre-Unit-7a Tauri `settings_reset` body
/// exactly. POST (not GET) because the call is destructive and
/// shouldn't be reachable via a browser-cached idempotent fetch.
///
/// LM5: Owner only (route floor Owner in `route_policy.rs`; this check is
/// the defence in depth). A reset rewrites every gated key at once —
/// re-opening the browser door, the tunnel login ingress, LAN and
/// air-gap — so a non-Owner gets 403 with nothing changed.
pub fn handle_settings_reset(actor: SettingsActor) -> CliResponse {
    handle_settings_reset_as(actor, actor.audit_user())
}

/// [`handle_settings_reset`] with the actor's label for the audit (MC-9).
pub fn handle_settings_reset_as(actor: SettingsActor, by: &str) -> CliResponse {
    if actor != SettingsActor::Owner {
        return forbidden("resetting settings requires the Owner role".to_string());
    }
    let k5_cli_was = k2_core::app_settings::k5_cli_beta();
    let cross_brand_was = k2_core::app_settings::load().cross_brand_clients;
    let channel_was = crate::update_routes::update_channel();
    // `compliance` is left as it is (Steward F-2): only the Owner's own
    // route changes it, with this computer's check for the owner token.
    match k2_core::app_settings::reset() {
        Ok(defaults) => {
            // The new k5 command is back to its default (off in brand k2: the
            // script goes back on the links; on in brand k5).
            crate::cli_beta_routes::after_reset(k5_cli_was, defaults.k5_cli_beta);
            // "Get beta updates" back to the build's default.
            if crate::update_routes::update_channel() != channel_was {
                crate::update_routes::channel_changed();
            }
            // Back off: other brands' sessions end, audited.
            crate::cross_brand_clients::after_write(cross_brand_was, defaults.cross_brand_clients, by);
            // Saved LLM logins back to the default store (files in 0.46.6);
            // a server leaving the vault gets any missing file written back.
            crate::llm_accounts_runtime::storage_setting_changed(&defaults.llm_accounts_storage, actor.audit_user());
            // Reset returns federation to its default (OFF) — sync it.
            k2_core::federation::set_enabled(defaults.federation_enabled);
            k2_core::compute::set_enabled(defaults.compute_preview);
            crate::usage_store::set_single_record(defaults.usage_single_record);
            crate::subscription_usage::agy::setting_changed(defaults.usage_antigravity_limits);
            k2_core::token_usage::agy::set_enabled(defaults.usage_antigravity_tokens);
            k2_core::terminal::agent_process_name::set_enabled(defaults.agent_process_names);
            k2_core::compute::set_ci_enabled(defaults.ci_preview);
            k2_core::compute::set_placement_policy(placement_policy_of(&defaults.compute_placement));
            k2_core::voice_preview::set_enabled(defaults.voice_rooms_preview);
            k2_core::home_chat::set_enabled(defaults.home_chat);
            k2_core::home_chat::set_push_enabled(defaults.home_chat_push);
            k2_core::home_chat::set_push_previews(defaults.home_chat_push_previews);
            k2_core::board_preview::set_enabled(defaults.board_file_preview);
            sync_org_chart(&defaults, k2_core::org_chart::enabled(), actor.audit_user());
            k2_core::voice_rooms::set_tunnel_enabled(defaults.voice_tunnel_preview);
            sync_permission_cards(defaults.permission_cards, actor.audit_user());
            crate::card_tiers::sync(defaults.card_tiers, defaults.general_cards, actor.audit_user());
            k2_core::permission::gate::set_card_for_switch(defaults.card_for_preview);
            sync_garden_access(defaults.garden_access, actor.audit_user());
            k2_core::deploy::set_enabled(defaults.apps);
            k2_core::deploy::set_process_engine(defaults.apps_process_engine);
            k2_core::deploy::set_auto_prepare(defaults.apps_auto_prepare);
            k2_core::deploy::set_engine_heal(defaults.apps_engine_heal);
            crate::apps::supervisor::spawn_stop_unwalled_if_off("owner");
            // …and the /v1 API switch back to its default (OFF) too (1c).
            k2_core::app_settings::set_api_enabled(defaults.api_enabled);
            k2_core::postal::set_enabled(defaults.postal_enabled);
            k2_core::airgap::set_setting_enabled(defaults.airgap);
            k2_core::listen::set_setting_lan(defaults.listen_lan);
            // Reset turns every multiplayer core off (their sessions close).
            let cores_report = crate::docs::cores::sync_multiplayer_cores(&defaults.multiplayer_cores, by);
            k2_core::agent_hooks::emit(
                k2_core::agent_hooks::HookEvent::SyncSettings,
                serde_json::Value::Null,
            );
            settings_answer(&defaults, (!cores_report.is_empty()).then_some(&cores_report))
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// The settings JSON a write answers with, plus `multiplayerCoresReport`
/// (§2.2) when the write touched the cores or a core changed. A client that
/// doesn't know the key ignores it.
fn settings_answer(settings: &k2_core::app_settings::AppSettings, cores: Option<&crate::docs::cores::Report>) -> CliResponse {
    let Some(r) = cores else {
        // Byte for byte what every other write answers.
        return match serde_json::to_string(settings) {
            Ok(body) => CliResponse::ok_json(body),
            Err(e) => CliResponse::bad_request(format!("serialize settings: {e}")),
        };
    };
    let mut v = match serde_json::to_value(settings) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("serialize settings: {e}")),
    };
    if let Some(o) = v.as_object_mut() {
        o.insert("multiplayerCoresReport".into(), r.to_json());
    }
    CliResponse::ok_json(v.to_string())
}

/// The stored `computePlacement` as the ranking it names (anything but
/// `v1` is v2; `app_settings::update` refuses other values).
pub(crate) fn placement_policy_of(wire: &str) -> k2_core::compute::PlacementPolicy {
    k2_core::compute::PlacementPolicy::from_wire(wire).unwrap_or(k2_core::compute::PlacementPolicy::V2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::with_temp_home;
    use k2_core::connect_users;

    /// Resolve the owner-or-admin bit exactly as the dispatcher does for
    /// `/cli/settings/update`, so these tests exercise the REAL gate chain
    /// (token → role → can-manage) rather than a hand-picked bool.
    fn can_manage(query: &str, owner_token: &str) -> bool {
        crate::routes::http::token_is_owner_or_admin(query, owner_token)
    }

    /// Admin or Member from the manage bit (callers that never mean Owner).
    fn tier(can_manage: bool) -> SettingsActor {
        if can_manage {
            SettingsActor::Admin
        } else {
            SettingsActor::Member
        }
    }

    #[test]
    fn owner_token_may_write_federation_enabled() {
        with_temp_home(|| {
            let cm = can_manage("token=ownertok", "ownertok");
            assert!(cm, "owner token must resolve to the manage tier");
            let r = handle_settings_update(br#"{"federationEnabled":true}"#, tier(cm));
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert!(
                k2_core::app_settings::load().federation_enabled,
                "owner write must persist"
            );
        });
    }

    #[test]
    fn admin_connect_user_may_write_federation_enabled() {
        with_temp_home(|| {
            connect_users::add_user("adminu", "password1").expect("add");
            connect_users::set_role("adminu", connect_users::Role::Admin).expect("promote");
            let tok = connect_users::create_session("adminu");
            let cm = can_manage(&format!("token={tok}"), "ownertok");
            assert!(cm, "Admin session must resolve to the manage tier");
            let r = handle_settings_update(br#"{"federationEnabled":true}"#, tier(cm));
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert!(k2_core::app_settings::load().federation_enabled);
        });
    }

    /// 0.40.43 (1c): an owner write of `apiEnabled` must persist AND sync
    /// the runtime mirror in the same request — the mirror is what
    /// `misc_routes::api_enabled()` reads per request, so this IS the
    /// no-restart property (surface flips live, no confirm+reboot dialog).
    /// Runs entirely with the env flags untouched; ends with the switch
    /// OFF so the process-wide mirror never leaks into other tests.
    #[test]
    fn owner_token_may_write_api_enabled_and_mirror_syncs_live() {
        with_temp_home(|| {
            let cm = can_manage("token=ownertok", "ownertok");
            assert!(cm, "owner token must resolve to the manage tier");

            let r = handle_settings_update(br#"{"apiEnabled":true}"#, tier(cm));
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert!(
                k2_core::app_settings::load().api_enabled,
                "owner write must persist"
            );
            assert!(
                k2_core::app_settings::api_enabled_setting(),
                "update must sync the runtime mirror in-request (the no-restart path)"
            );

            // …and back OFF (also restores process state for other tests).
            let r = handle_settings_update(br#"{"apiEnabled":false}"#, tier(cm));
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert!(!k2_core::app_settings::load().api_enabled);
            assert!(
                !k2_core::app_settings::api_enabled_setting(),
                "disable must sync the mirror OFF just as immediately"
            );
        });
    }

    /// 1c: reset() returns `apiEnabled` to its OFF default and syncs the
    /// mirror down with it — a reset must never leave the /v1 surface open.
    #[test]
    fn reset_returns_api_enabled_to_off_and_syncs_mirror() {
        with_temp_home(|| {
            let r = handle_settings_update(br#"{"apiEnabled":true}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert!(k2_core::app_settings::api_enabled_setting());

            let r = handle_settings_reset(SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert!(!k2_core::app_settings::load().api_enabled);
            assert!(
                !k2_core::app_settings::api_enabled_setting(),
                "reset must sync the mirror OFF"
            );
        });
    }

    #[test]
    fn member_connect_user_gets_403_and_value_unchanged() {
        with_temp_home(|| {
            connect_users::add_user("memberu", "password1").expect("add");
            let tok = connect_users::create_session("memberu");
            let query = format!("token={tok}");
            // The hole this closes: token_ok ADMITS the Member session…
            assert!(crate::routes::http::token_ok(&query, "ownertok"));
            // …but the manage tier must not.
            let cm = can_manage(&query, "ownertok");
            assert!(!cm, "Member session must NOT resolve to the manage tier");
            for body in [
                // Gate is on key PRESENCE — enabling, disabling, and the
                // consent / DNS-manage keys are all barred for a Member.
                br#"{"federationEnabled":true}"#.as_slice(),
                br#"{"federationEnabled":false}"#.as_slice(),
                br#"{"allowRemoteInstruct":true}"#.as_slice(),
                br#"{"apiEnabled":true}"#.as_slice(),
                br#"{"apiEnabled":false}"#.as_slice(),
                br#"{"dnsManageEnabled":true}"#.as_slice(),
                br#"{"agentsCanCreateConnections":true}"#.as_slice(),
                br#"{"remoteSessionsEnabled":true}"#.as_slice(),
                br#"{"webClientEnabled":false}"#.as_slice(),
            ] {
                let r = handle_settings_update(body, tier(cm));
                assert_eq!(r.status, "403 Forbidden", "got: {}", r.body);
                assert!(
                    r.body.contains("Owner or Admin"),
                    "error must name the required role, got: {}",
                    r.body
                );
            }
            let s = k2_core::app_settings::load();
            assert!(!s.federation_enabled, "403 must leave the value unchanged");
            assert!(!s.allow_remote_instruct, "403 must leave the value unchanged");
            assert!(!s.api_enabled, "403 must leave the value unchanged");
            assert!(
                !k2_core::app_settings::api_enabled_setting(),
                "403 must never sync the /v1 mirror"
            );
            assert!(!s.dns_manage_enabled, "403 must leave the value unchanged");
            assert!(
                !s.agents_can_create_connections,
                "403 must leave the value unchanged"
            );
            assert!(!s.remote_sessions_enabled, "403 must leave the value unchanged");
            // Product default ON — Member force-off must not land.
            assert!(
                s.web_client_enabled,
                "403 must leave webClientEnabled at its ON default"
            );
        });
    }

    #[test]
    fn member_may_still_write_ungated_settings() {
        with_temp_home(|| {
            // Member tier (can_manage=false) writing a key OUTSIDE
            // REMOTE_ACCESS_KEYS keeps today's token_ok-only behavior.
            let r = handle_settings_update(br#"{"defaultAgent":"codex"}"#, SettingsActor::Member);
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert_eq!(k2_core::app_settings::load().default_agent, "codex");
        });
    }

    #[test]
    fn mixed_payload_from_member_is_atomic_403() {
        with_temp_home(|| {
            // Gated + ungated keys in ONE payload from a Member: the WHOLE
            // request is rejected — the ungated key must not half-apply.
            let r = handle_settings_update(
                br#"{"federationEnabled":true,"defaultAgent":"codex"}"#,
                SettingsActor::Member,
            );
            assert_eq!(r.status, "403 Forbidden", "got: {}", r.body);
            let s = k2_core::app_settings::load();
            assert!(!s.federation_enabled, "gated key must be unchanged");
            assert_eq!(s.default_agent, "claude", "ungated key must be unchanged too");
        });
    }

    /// MCS4 security fix: the Email Link OAuth app keys (client ids and the
    /// Microsoft tenant) are Admin-floor like `k2 mail oauth-config set`.
    /// A Member login is refused for EACH key with nothing written; an
    /// Admin login writes them.
    #[test]
    fn member_login_cannot_write_mail_oauth_app_keys() {
        with_temp_home(|| {
            let member = session_actor("memberoauth", connect_users::Role::Member);
            assert_eq!(member, SettingsActor::Member);
            for (key, value) in [
                ("mailOauthMicrosoftTenant", "attacker-tenant.onmicrosoft.com"),
                ("mailOauthMicrosoftClientId", "attacker-ms-client"),
                ("mailOauthGmailClientId", "attacker.apps.googleusercontent.com"),
            ] {
                let body = serde_json::json!({ key: value }).to_string();
                let r = handle_settings_update(body.as_bytes(), member);
                assert_eq!(r.status, "403 Forbidden", "{key}: {}", r.body);
                assert!(r.body.contains(key), "the refusal names {key}: {}", r.body);
                assert!(r.body.contains("Owner or Admin"), "{key}: {}", r.body);
                // Mixed with an ungated key: still nothing written.
                let mixed = serde_json::json!({ key: value, "defaultAgent": "codex" }).to_string();
                let r = handle_settings_update(mixed.as_bytes(), member);
                assert_eq!(r.status, "403 Forbidden", "{key} mixed: {}", r.body);
            }
            let s = k2_core::app_settings::load();
            assert_eq!(s.mail_oauth_microsoft_tenant, "", "tenant unchanged");
            assert_eq!(s.mail_oauth_microsoft_client_id, "", "Microsoft client unchanged");
            assert_eq!(s.mail_oauth_gmail_client_id, "", "Gmail client unchanged");
            assert_eq!(s.default_agent, "claude", "the mixed payload never half-applied");

            let admin = session_actor("adminoauth", connect_users::Role::Admin);
            let r = handle_settings_update(
                br#"{"mailOauthMicrosoftTenant":"organizations","mailOauthMicrosoftClientId":"ms-app","mailOauthGmailClientId":"g.apps.googleusercontent.com"}"#,
                admin,
            );
            assert_eq!(r.status, "200 OK", "Admin writes them: {}", r.body);
            let s = k2_core::app_settings::load();
            assert_eq!(s.mail_oauth_microsoft_tenant, "organizations");
            assert_eq!(s.mail_oauth_microsoft_client_id, "ms-app");
            assert_eq!(s.mail_oauth_gmail_client_id, "g.apps.googleusercontent.com");
        });
    }

    /// Sessions for each login tier, resolved the way the dispatcher does.
    fn session_actor(username: &str, role: connect_users::Role) -> SettingsActor {
        connect_users::add_user(username, "password1").expect("add");
        connect_users::set_role(username, role).expect("role");
        let tok = connect_users::create_session(username);
        SettingsActor::from_query(&format!("token={tok}"), "ownertok")
    }

    #[test]
    fn actor_resolves_owner_admin_member() {
        with_temp_home(|| {
            assert_eq!(
                SettingsActor::from_query("token=ownertok", "ownertok"),
                SettingsActor::Owner
            );
            assert_eq!(
                session_actor("ownerlogin", connect_users::Role::Owner),
                SettingsActor::Owner
            );
            assert_eq!(
                session_actor("adminlogin", connect_users::Role::Admin),
                SettingsActor::Admin
            );
            assert_eq!(
                session_actor("memberlogin", connect_users::Role::Member),
                SettingsActor::Member
            );
        });
    }

    /// LM5: listen / air-gap / push gateway / companion keys are Owner
    /// only. Admin and Member get an atomic 403 and nothing changes.
    #[test]
    fn owner_only_keys_refused_for_admin_and_member() {
        with_temp_home(|| {
            let admin = session_actor("adminlm5", connect_users::Role::Admin);
            let member = session_actor("memberlm5", connect_users::Role::Member);
            assert_eq!(admin, SettingsActor::Admin);
            assert_eq!(member, SettingsActor::Member);
            for actor in [admin, member] {
                for body in [
                    br#"{"listenLan":true}"#.as_slice(),
                    br#"{"listenLan":false}"#.as_slice(),
                    br#"{"lanScope":"any"}"#.as_slice(),
                    br#"{"lanAdvertise":"http://10.0.0.5:1"}"#.as_slice(),
                    br#"{"airgap":true}"#.as_slice(),
                    br#"{"airgap":false}"#.as_slice(),
                    br#"{"pushGatewayUrl":"https://evil.example"}"#.as_slice(),
                    br#"{"pushGatewayToken":"t"}"#.as_slice(),
                    br#"{"companion":{}}"#.as_slice(),
                    br#"{"listenLan":true,"defaultAgent":"codex"}"#.as_slice(),
                ] {
                    let r = handle_settings_update(body, actor);
                    assert_eq!(r.status, "403 Forbidden", "{actor:?}: got {}", r.body);
                    assert!(
                        r.body.contains("requires the Owner role"),
                        "{actor:?}: error must name the Owner role, got {}",
                        r.body
                    );
                }
            }
            let s = k2_core::app_settings::load();
            assert!(!s.listen_lan, "403 must leave listenLan off");
            assert!(!s.airgap, "403 must leave airgap off");
            assert_eq!(s.push_gateway_url, None);
            assert_eq!(s.push_gateway_token, None);
            assert_eq!(s.default_agent, "claude", "mixed payload must not half-apply");
            // An Admin still manages the remote-access keys.
            let r = handle_settings_update(br#"{"federationEnabled":false}"#, admin);
            assert_eq!(r.status, "200 OK", "Admin keeps its tier: {}", r.body);
        });
    }

    /// The control-host fallback switch is the Owner's alone: an Admin or
    /// Member gets an atomic 403 with nothing written; the Owner's write
    /// lands and the switch reads it.
    #[test]
    fn control_host_fallback_is_owner_only() {
        with_temp_home(|| {
            let _e = k2_core::test_env::EnvVar::remove(k2_core::control_hosts::SWITCH_ENV);
            let admin = session_actor("adminhosts", connect_users::Role::Admin);
            let member = session_actor("memberhosts", connect_users::Role::Member);
            for actor in [admin, member] {
                let r = handle_settings_update(br#"{"controlHostFallback":true}"#, actor);
                assert_eq!(r.status, "403 Forbidden", "{actor:?}: got {}", r.body);
                assert!(r.body.contains("requires the Owner role"), "{actor:?}: {}", r.body);
            }
            assert!(!k2_core::app_settings::load().control_host_fallback, "403 must leave it off");
            assert!(!k2_core::control_hosts::switch_on());
            let r = handle_settings_update(br#"{"controlHostFallback":true}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(k2_core::app_settings::load().control_host_fallback);
            assert!(k2_core::control_hosts::switch_on());
        });
    }

    /// The owner's old display name is the Owner's alone: an Admin or
    /// Member gets an atomic 403 with nothing written (a plain key beside
    /// it isn't kept either); the owner token and an Owner login write it.
    #[test]
    fn owner_display_name_is_owner_only() {
        with_temp_home(|| {
            let admin = session_actor("adminodn", connect_users::Role::Admin);
            let member = session_actor("memberodn", connect_users::Role::Member);
            let owner_login = session_actor("ownerodn", connect_users::Role::Owner);
            assert_eq!(owner_login, SettingsActor::Owner);
            for actor in [admin, member] {
                for body in [
                    br#"{"ownerDisplayName":"Someone Else"}"#.as_slice(),
                    br#"{"ownerDisplayName":""}"#.as_slice(),
                    br#"{"ownerDisplayName":"Someone Else","defaultAgent":"codex"}"#.as_slice(),
                ] {
                    let r = handle_settings_update(body, actor);
                    assert_eq!(r.status, "403 Forbidden", "{actor:?}: got {}", r.body);
                    assert!(r.body.contains("requires the Owner role"), "{actor:?}: {}", r.body);
                }
            }
            let s = k2_core::app_settings::load();
            assert_eq!(s.owner_display_name, None, "403 must write nothing");
            assert_eq!(s.default_agent, "claude", "mixed payload must not half-apply");
            let r = handle_settings_update(br#"{"ownerDisplayName":"Owner Name"}"#, owner_login);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert_eq!(k2_core::app_settings::load().owner_display_name.as_deref(), Some("Owner Name"));
            let r = handle_settings_update(
                br#"{"ownerDisplayName":"Owner Token"}"#,
                SettingsActor::from_query("token=ownertok", "ownertok"),
            );
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert_eq!(k2_core::app_settings::load().owner_display_name.as_deref(), Some("Owner Token"));
        });
    }

    /// 0.46.17 (kit v0.23.0): "Save every change immediately" is the
    /// Owner's alone: an Admin or Member gets an atomic 403 with nothing
    /// written, a non-boolean is a 400, and the Owner's write lands.
    #[test]
    fn docs_save_immediately_is_owner_only_and_a_boolean() {
        with_temp_home(|| {
            let admin = session_actor("adminsaves", connect_users::Role::Admin);
            let member = session_actor("membersaves", connect_users::Role::Member);
            for actor in [admin, member] {
                for body in [br#"{"docsSaveImmediately":true}"#.as_slice(), br#"{"docsSaveImmediately":true,"defaultAgent":"codex"}"#.as_slice()] {
                    let r = handle_settings_update(body, actor);
                    assert_eq!(r.status, "403 Forbidden", "{actor:?}: got {}", r.body);
                    assert!(r.body.contains("docsSaveImmediately") && r.body.contains("requires the Owner role"), "{actor:?}: {}", r.body);
                }
            }
            let s = k2_core::app_settings::load();
            assert!(!s.docs_save_immediately, "a 403 leaves it off");
            assert_eq!(s.default_agent, "claude", "a mixed payload must not half-apply");
            for bad in [br#"{"docsSaveImmediately":"yes"}"#.as_slice(), br#"{"docsSaveImmediately":1}"#.as_slice()] {
                let r = handle_settings_update(bad, SettingsActor::Owner);
                assert_eq!(r.status, "400 Bad Request", "got {}", r.body);
            }
            assert!(!k2_core::app_settings::load().docs_save_immediately);
            let r = handle_settings_update(br#"{"docsSaveImmediately":true}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(k2_core::app_settings::load().docs_save_immediately, "the Owner's write lands");
            let r = handle_settings_update(br#"{"docsSaveImmediately":false}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(!k2_core::app_settings::load().docs_save_immediately);
        });
    }

    /// 0.46.6: the K2 Connect account server address decides where account
    /// passwords go: Owner only, validated, stored normalized, cleared by "".
    #[test]
    fn connect_db_url_is_owner_only_and_validated() {
        with_temp_home(|| {
            let admin = session_actor("admindb", connect_users::Role::Admin);
            let member = session_actor("memberdb", connect_users::Role::Member);
            for actor in [admin, member] {
                let r = handle_settings_update(br#"{"connectDbUrl":"https://evil.example"}"#, actor);
                assert_eq!(r.status, "403 Forbidden", "{actor:?}: got {}", r.body);
            }
            assert_eq!(k2_core::app_settings::load().connect_db_url, "");
            for bad in [
                br#"{"connectDbUrl":"http://db.example.test"}"#.as_slice(),
                br#"{"connectDbUrl":"https://u:p@db.example.test"}"#.as_slice(),
                br#"{"connectDbUrl":42}"#.as_slice(),
            ] {
                let r = handle_settings_update(bad, SettingsActor::Owner);
                assert_eq!(r.status, "400 Bad Request", "got {}", r.body);
            }
            let r = handle_settings_update(br#"{"connectDbUrl":"https://db.example.test/"}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert_eq!(k2_core::app_settings::load().connect_db_url, "https://db.example.test");
            let r = handle_settings_update(br#"{"connectDbUrl":""}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert_eq!(k2_core::app_settings::load().connect_db_url, "");
            // Never written while empty: settings.json stays as before.
            assert!(!r.body.contains("connectDbUrl"), "{}", r.body);
        });
    }

    /// Permission cards (prd-agent-settings-cards-v1 §2.1): the global
    /// switch defaults ON from 0.46.11, and an Admin or a Member can't turn
    /// it off, or clear the one-time pass's mark (atomic 403). The Owner's
    /// write, which flips the process-wide gate, is tested in its own
    /// process (tests/permission_gate_integration.rs): flipping it here
    /// would race the tests in this binary that walk the route tables and
    /// `/boot-status`.
    #[test]
    fn permission_cards_switch_is_owner_only_and_defaults_on() {
        with_temp_home(|| {
            assert!(k2_core::app_settings::load().permission_cards, "the switch defaults on (0.46.11)");
            let admin = session_actor("adminpc", connect_users::Role::Admin);
            let member = session_actor("memberpc", connect_users::Role::Member);
            for actor in [admin, member] {
                for body in [
                    &br#"{"permissionCards":false,"defaultAgent":"codex"}"#[..],
                    &br#"{"permissionCardsDefaultApplied":false,"defaultAgent":"codex"}"#[..],
                ] {
                    let r = handle_settings_update(body, actor);
                    assert_eq!(r.status, "403 Forbidden", "{actor:?}: {}", r.body);
                    assert!(r.body.contains("requires the Owner role"), "{actor:?}: {}", r.body);
                }
            }
            let s = k2_core::app_settings::load();
            assert!(s.permission_cards, "403 leaves it on");
            assert_eq!(s.default_agent, "claude", "nothing half-applied");
        });
    }

    /// Garden access has no off switch (0.46.3):
    /// `/cli/settings/get` says `gardenAccess: true`; the Owner's write of
    /// `false` is a 400 with nothing half-applied and the flow still on; an
    /// Admin or Member sending the key at all is a 403; reset keeps it on;
    /// no settings write records a flip.
    #[test]
    fn garden_access_is_always_on_and_no_settings_write_turns_it_off() {
        use k2_core::zen::garden_access as ga;
        with_temp_home(|| {
            let _db = k2_core::db::scoped_for_test();
            let was = ga::set_switch(true);
            let got: serde_json::Value = serde_json::from_str(&handle_settings_get().body).expect("settings json");
            assert_eq!(got["gardenAccess"], serde_json::Value::Bool(true), "settings/get carries true");
            let r = handle_settings_update(br#"{"gardenAccess":false,"defaultAgent":"codex"}"#, SettingsActor::Owner);
            assert!(r.status.starts_with("400"), "{} {}", r.status, r.body);
            assert!(r.body.contains("can't be turned off"), "{}", r.body);
            let s = k2_core::app_settings::load();
            assert!(s.garden_access, "still on");
            assert_eq!(s.default_agent, "claude", "nothing half-applied");
            assert!(ga::enabled(), "the flow stays on");
            for actor in [
                session_actor("admingaccess", connect_users::Role::Admin),
                session_actor("membergaccess", connect_users::Role::Member),
            ] {
                let r = handle_settings_update(br#"{"gardenAccess":false}"#, actor);
                assert_eq!(r.status, "403 Forbidden", "{actor:?}: {}", r.body);
            }
            let r = handle_settings_update(br#"{"gardenAccess":true}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "true is a no-op: {}", r.body);
            let r = handle_settings_reset(SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(ga::enabled(), "reset keeps it on");
            assert!(k2_core::app_settings::load().garden_access);
            let flips = k2_core::auth_audit::read_all()
                .expect("audit")
                .into_iter()
                .filter(|e| e["event"] == ga::AUDIT_SWITCH_EVENT)
                .count();
            assert_eq!(flips, 0, "no settings write flips anything");
            ga::set_switch(was);
        });
    }

    /// Garden access G24 (A6) at the upgrade boot: the one-time pass
    /// rewrites every workspace's k2-zen skill to the editor-list text,
    /// headless; the person's tail stays, and a hand-edited skill gets a
    /// `.proposed` sibling instead.
    #[test]
    fn the_upgrade_boot_rewrites_the_zen_skill_in_every_workspace() {
        use k2_core::zen::garden_access as ga;
        use k2_core::zen::skill::{generate_k2_zen_skill_for, SKILL_DESCRIPTION};
        with_temp_home(|| {
            let _db = k2_core::db::scoped_for_test();
            let was = ga::set_switch(false);
            k2_core::zen::ZenFiles::local().setup().expect("zen setup");
            let home = std::env::var("HOME").expect("HOME");
            let ws_a = std::path::Path::new(&home).join("ws-a");
            let ws_b = std::path::Path::new(&home).join("ws-b");
            {
                let h = k2_core::db::shared();
                let conn = h.lock();
                for (id, p) in [("w-a", &ws_a), ("w-b", &ws_b)] {
                    std::fs::create_dir_all(p).expect("ws dir");
                    conn.execute(
                        "INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)",
                        rusqlite::params![id, p.to_str().expect("utf8")],
                    )
                    .expect("ws");
                }
            }
            let skill = |p: &std::path::Path| p.join(".k2/skills/k2-zen/SKILL.md");
            // Seeded by 0.46.2 (the old text).
            for p in [&ws_a, &ws_b] {
                assert!(k2_core::workspace::skill_regen::ensure_zen_skill(&p.join(".k2"), true), "seeded");
            }
            let a_old = format!("{}\nmy notes\n", std::fs::read_to_string(skill(&ws_a)).expect("a").trim_end());
            std::fs::write(skill(&ws_a), &a_old).expect("a tail");
            // The skill's heading names the brand's product ("# K2 Zen Gardens" in brand k2).
            let b_seeded = std::fs::read_to_string(skill(&ws_b)).expect("b");
            let b_edit = b_seeded.replacen(&format!("# {} Zen Gardens", k2_core::brand::PRODUCT_NAME), "# My Zen notes", 1);
            assert_ne!(b_edit, b_seeded, "the hand edit changed the seeded skill");
            std::fs::write(skill(&ws_b), &b_edit).expect("b edit");
            let old_body = generate_k2_zen_skill_for(false);
            let on_body = generate_k2_zen_skill_for(true);
            assert!(a_old.contains(old_body.trim()), "seeded with 0.46.2's text");
            // The brand's command ("k2 zen" in brand k2, "k5 zen" in brand k5).
            assert!(SKILL_DESCRIPTION.contains(&format!("{} zen", k2_core::brand::CLI_NAME)), "{SKILL_DESCRIPTION}");

            assert!(crate::garden_access::boot(), "the upgrade boot runs the pass");
            assert!(ga::enabled());
            let a_on = std::fs::read_to_string(skill(&ws_a)).expect("a on");
            assert!(a_on.contains(on_body.trim()), "the list text");
            assert!(a_on.contains("Edit a Garden only when"), "who may edit");
            assert!(!a_on.contains(old_body.trim()), "0.46.2's body is gone");
            assert!(a_on.trim_end().ends_with("my notes"), "the person's tail stays: {a_on}");
            assert_eq!(std::fs::read_to_string(skill(&ws_b)).expect("b on"), b_edit, "a hand-edited skill isn't overwritten");
            let proposed = std::fs::read_to_string(skill(&ws_b).with_extension("md.proposed")).expect("b proposed");
            assert!(proposed.contains("Edit a Garden only when"), "it gets the new text beside it");
            ga::set_switch(was);
        });
    }

    #[test]
    fn owner_may_write_owner_only_keys() {
        with_temp_home(|| {
            let r = handle_settings_update(
                br#"{"pushGatewayUrl":"https://push.example"}"#,
                SettingsActor::Owner,
            );
            assert_eq!(r.status, "200 OK", "got: {}", r.body);
            assert_eq!(
                k2_core::app_settings::load().push_gateway_url.as_deref(),
                Some("https://push.example")
            );
        });
    }

    /// Agent names in Activity Monitor: off by default, Owner only, and a
    /// write flips the spawn path's mirror at once (no restart).
    #[test]
    fn agent_process_names_is_owner_only_and_mirrored() {
        use k2_core::terminal::agent_process_name as apn;
        with_temp_home(|| {
            assert!(!k2_core::app_settings::load().agent_process_names, "default off");
            let admin = session_actor("adminapn", connect_users::Role::Admin);
            let member = session_actor("memberapn", connect_users::Role::Member);
            for actor in [admin, member] {
                let r = handle_settings_update(br#"{"agentProcessNames":true}"#, actor);
                assert_eq!(r.status, "403 Forbidden", "{actor:?}: {}", r.body);
            }
            assert!(!k2_core::app_settings::load().agent_process_names, "403 leaves it off");
            assert!(!apn::enabled(), "403 leaves the mirror off");

            let r = handle_settings_update(br#"{"agentProcessNames":true}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "owner: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["agentProcessNames"], serde_json::json!(true), "{}", r.body);
            assert!(k2_core::app_settings::load().agent_process_names);
            assert!(apn::enabled(), "the mirror follows the write");

            let r = handle_settings_update(br#"{"agentProcessNames":false}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "owner off: {}", r.body);
            assert!(!apn::enabled(), "off goes straight back");
        });
    }

    /// 0.46.1: `pushMessagePreviews` defaults on, a Member can't flip it
    /// (atomic 403), and an Admin or the Owner can.
    #[test]
    fn push_message_previews_is_owner_or_admin_only() {
        with_temp_home(|| {
            assert!(k2_core::app_settings::load().push_message_previews, "default on");
            let admin = session_actor("adminpv", connect_users::Role::Admin);
            let member = session_actor("memberpv", connect_users::Role::Member);
            let r = handle_settings_update(br#"{"pushMessagePreviews":false,"defaultAgent":"codex"}"#, member);
            assert_eq!(r.status, "403 Forbidden", "member: {}", r.body);
            assert!(r.body.contains("pushMessagePreviews"), "{}", r.body);
            let s = k2_core::app_settings::load();
            assert!(s.push_message_previews, "403 leaves it on");
            assert_eq!(s.default_agent, "claude", "nothing half-applied");
            let r = handle_settings_update(br#"{"pushMessagePreviews":false}"#, admin);
            assert_eq!(r.status, "200 OK", "admin: {}", r.body);
            assert!(!k2_core::app_settings::load().push_message_previews);
            let r = handle_settings_update(br#"{"pushMessagePreviews":true}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "owner: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["pushMessagePreviews"], true, "the merged settings carry the key");
        });
    }

    /// "Get beta updates": a Member is refused (atomic 403), an Admin and
    /// the Owner set it, a non-boolean is a 400 with nothing written, and a
    /// change is audited and forgets the other feed's latest-known version.
    #[test]
    fn beta_updates_is_owner_or_admin_and_takes_booleans() {
        with_temp_home(|| {
            assert_eq!(k2_core::app_settings::load().beta_updates, None, "unset by default");
            let admin = session_actor("adminbeta", connect_users::Role::Admin);
            let member = session_actor("memberbeta", connect_users::Role::Member);
            let r = handle_settings_update(br#"{"betaUpdates":true,"defaultAgent":"codex"}"#, member);
            assert_eq!(r.status, "403 Forbidden", "member: {}", r.body);
            assert!(r.body.contains("betaUpdates") && r.body.contains("Owner or Admin"), "{}", r.body);
            let s = k2_core::app_settings::load();
            assert_eq!(s.beta_updates, None, "403 writes nothing");
            assert_eq!(s.default_agent, "claude", "nothing half-applied");
            for bad in [br#"{"betaUpdates":"yes"}"#.as_slice(), br#"{"betaUpdates":null}"#.as_slice()] {
                let r = handle_settings_update(bad, SettingsActor::Owner);
                assert_eq!(r.status, "400 Bad Request", "{}", r.body);
                assert!(r.body.contains("betaUpdates must be true or false"), "{}", r.body);
            }
            assert_eq!(k2_core::app_settings::load().beta_updates, None);
            let r = handle_settings_update(br#"{"betaUpdates":true}"#, admin);
            assert_eq!(r.status, "200 OK", "admin: {}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["betaUpdates"], true, "the merged settings carry the key");
            assert_eq!(k2_core::app_settings::load().beta_updates, Some(true));
            let r = handle_settings_update(br#"{"betaUpdates":false}"#, SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "owner: {}", r.body);
            assert_eq!(k2_core::app_settings::load().beta_updates, Some(false));
            assert_eq!(crate::update_routes::update_channel(), k2_core::update_channel::Channel::Stable);
            if k2_core::update_channel::AVAILABLE {
                let lines = std::fs::read_to_string(k2_core::auth_audit::path()).expect("audit log");
                assert!(lines.contains("update.channel"), "the flip is audited: {lines}");
            }
            let r = handle_settings_reset(SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert_eq!(k2_core::app_settings::load().beta_updates, None, "a reset forgets the choice");
        });
    }

    /// TP4: the fleet push gateway token is shown to the owner daemon
    /// token only. `handle_settings_get` (what `cli::dispatch` serves to
    /// logins and agent sockets) nulls it and strips URL userinfo; the
    /// unredacted handler still has it; the update/reset echo is redacted
    /// the same way unless `reveal`.
    #[test]
    fn push_gateway_token_is_redacted_for_everyone_but_the_owner_token() {
        with_temp_home(|| {
            let r = handle_settings_update(
                br#"{"pushGatewayUrl":"https://svc:pw@push.example/push/dispatch","pushGatewayToken":"fleet-secret-123"}"#,
                SettingsActor::Owner,
            );
            assert_eq!(r.status, "200 OK", "owner write: {}", r.body);

            let owner: serde_json::Value =
                serde_json::from_str(&handle_settings_get_unredacted().body).expect("json");
            assert_eq!(owner["pushGatewayToken"], "fleet-secret-123");
            assert_eq!(owner["pushGatewayUrl"], "https://svc:pw@push.example/push/dispatch");

            for (label, resp) in [
                ("settings/get handler", handle_settings_get()),
                ("cli::dispatch GET chain", crate::cli::dispatch("/cli/settings/get", &Default::default())),
                (
                    "update echo",
                    redact_settings_response(
                        handle_settings_update(br#"{"defaultAgent":"codex"}"#, SettingsActor::Member),
                        false,
                    ),
                ),
            ] {
                assert_eq!(resp.status, "200 OK", "{label}: {}", resp.body);
                assert!(!resp.body.contains("fleet-secret-123"), "{label} leaked the token: {}", resp.body);
                assert!(!resp.body.contains("svc:pw"), "{label} leaked URL userinfo: {}", resp.body);
                let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
                assert!(v["pushGatewayToken"].is_null(), "{label}: {v}");
                assert_eq!(v["pushGatewayUrl"], "https://push.example/push/dispatch", "{label}");
                // The rest of the settings are untouched.
                assert!(v.get("defaultAgent").is_some(), "{label}: other keys stay");
            }

            let revealed = redact_settings_response(handle_settings_get_unredacted(), true);
            assert!(revealed.body.contains("fleet-secret-123"), "reveal=true keeps the owner view");
            // The redaction is display-only: the stored token is intact.
            assert_eq!(
                k2_core::app_settings::load().push_gateway_token.as_deref(),
                Some("fleet-secret-123")
            );
        });
    }

    /// The legacy Companion ngrok token and password hash: with the ngrok
    /// server gone, `companion` is no longer a setting. An owner write of
    /// the block is dropped, nothing stores it, and no read (owner token
    /// or not) shows it.
    #[test]
    fn companion_ngrok_token_and_password_hash_are_never_stored_or_served() {
        with_temp_home(|| {
            let r = handle_settings_update(
                br#"{"companion":{"ngrokAuthToken":"ngrok-secret-456","passwordHash":"$argon2id$hash-789"}}"#,
                SettingsActor::Owner,
            );
            assert_eq!(r.status, "200 OK", "owner write: {}", r.body);

            for (label, resp) in [
                ("owner-token read", handle_settings_get_unredacted()),
                ("settings/get handler", handle_settings_get()),
                ("cli::dispatch GET chain", crate::cli::dispatch("/cli/settings/get", &Default::default())),
            ] {
                assert_eq!(resp.status, "200 OK", "{label}: {}", resp.body);
                assert!(!resp.body.contains("ngrok-secret-456"), "{label} leaked the ngrok token: {}", resp.body);
                assert!(!resp.body.contains("hash-789"), "{label} leaked the password hash: {}", resp.body);
                let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
                assert!(v.get("companion").is_none(), "{label}: no companion block: {v}");
            }

            let file = k2_core::paths::k2_home().join("settings.json");
            let raw = std::fs::read_to_string(&file).expect("settings.json written by the update");
            assert!(!raw.contains("ngrok-secret-456") && !raw.contains("hash-789"), "stored: {raw}");
        });
    }

    #[test]
    fn strip_url_userinfo_only_touches_the_authority() {
        assert_eq!(strip_url_userinfo("https://push.k2.dev"), "https://push.k2.dev");
        assert_eq!(strip_url_userinfo("https://a:b@push.k2.dev/x"), "https://push.k2.dev/x");
        assert_eq!(strip_url_userinfo("https://a@h/p?q=x@y"), "https://h/p?q=x@y");
        assert_eq!(strip_url_userinfo("https://h/p@x"), "https://h/p@x");
        assert_eq!(strip_url_userinfo("not a url"), "not a url");
        // Error responses pass through untouched.
        let err = CliResponse::bad_request("nope".to_string());
        assert_eq!(redact_settings_response(err, false).status, "400 Bad Request");
    }

    /// LM5: a reset re-opens the browser door and flips the tunnel login
    /// ingress back to default, so only the Owner may do it. Admin and
    /// Member get 403 and every value stays as the Owner left it.
    #[test]
    fn reset_is_owner_only_and_non_owner_changes_nothing() {
        with_temp_home(|| {
            let r = handle_settings_update(
                br#"{"webClientEnabled":false,"connectLoginIngress":"off","defaultAgent":"codex"}"#,
                SettingsActor::Owner,
            );
            assert_eq!(r.status, "200 OK", "owner setup: {}", r.body);
            let admin = session_actor("adminreset", connect_users::Role::Admin);
            let member = session_actor("memberreset", connect_users::Role::Member);
            for actor in [admin, member] {
                let r = handle_settings_reset(actor);
                assert_eq!(r.status, "403 Forbidden", "{actor:?}: got {}", r.body);
                assert!(r.body.contains("Owner role"), "{}", r.body);
                let s = k2_core::app_settings::load();
                assert!(!s.web_client_enabled, "{actor:?} reset must not re-enable the web client");
                assert_eq!(s.connect_login_ingress, "off", "{actor:?} reset must not reopen ingress");
                assert_eq!(s.default_agent, "codex", "{actor:?} reset must change nothing");
            }
            let r = handle_settings_reset(SettingsActor::Owner);
            assert_eq!(r.status, "200 OK", "owner reset: {}", r.body);
            assert!(k2_core::app_settings::load().web_client_enabled, "owner reset restores defaults");
        });
    }

    /// Settings → Cores → Multiplayer (§2.2, MC-2): the owner token and an
    /// Admin login flip a core (persisted, the mirror follows, the answer
    /// carries `multiplayerCoresReport`, the audit names the person); a
    /// Member gets an atomic 403 with nothing written, also in a mixed
    /// payload with an ungated key; an unknown core is refused and writes
    /// nothing; reset turns every core off.
    #[test]
    fn multiplayer_cores_are_owner_or_admin_and_audited_by_name() {
        let _m = crate::docs::cores::tests::mirror_lock();
        with_temp_home(|| {
            crate::docs::cores::tests::all_off();
            let r = handle_settings_update_as(br#"{"multiplayerCores":{"markdown":true}}"#, SettingsActor::Owner, "owner-token");
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["multiplayerCores"], serde_json::json!({"markdown": true}));
            assert_eq!(
                v["multiplayerCoresReport"],
                serde_json::json!({"changed": [{"core": "markdown", "on": true}], "closed": 0, "written": 0, "failed": [], "paths": []})
            );
            assert!(crate::docs::cores::is_on("markdown"), "the mirror follows the write");
            assert!(k2_core::docs_cores::is_on(&k2_core::app_settings::load().multiplayer_cores, "markdown"), "persisted");

            connect_users::add_user("anna", "password1").expect("add");
            connect_users::set_role("anna", connect_users::Role::Admin).expect("admin");
            let tok = connect_users::create_session("anna");
            let admin = SettingsActor::from_query(&format!("token={tok}"), "ownertok");
            assert_eq!(admin, SettingsActor::Admin);
            let r = handle_settings_update_as(br#"{"multiplayerCores":{"text":true}}"#, admin, "user:anna");
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(crate::docs::cores::is_on("text"));
            let line = k2_core::auth_audit::tail(1000)
                .expect("audit")
                .into_iter()
                .filter(|e| e["event"] == "doc-core-switch")
                .last()
                .expect("a doc-core-switch line");
            assert_eq!(line["user"], "user:anna", "the audit names the person, not the role");
            assert_eq!(line["outcome"], "core=text on=true closed=0 written=0 failed=0");

            connect_users::add_user("mo", "password1").expect("add mo");
            let mtok = connect_users::create_session("mo");
            let member = SettingsActor::from_query(&format!("token={mtok}"), "ownertok");
            assert_eq!(member, SettingsActor::Member);
            let file_before = k2_core::app_settings::load();
            for body in [
                r#"{"multiplayerCores":{"markdown":false}}"#,
                r#"{"multiplayerCores":{"any-file":true},"defaultAgent":"codex"}"#,
            ] {
                let r = handle_settings_update_as(body.as_bytes(), member, "user:mo");
                assert_eq!(r.status, "403 Forbidden", "{body}: {}", r.body);
                assert!(r.body.contains(r#"updating \"multiplayerCores\" requires the Owner or Admin role"#), "{}", r.body);
            }
            let after = k2_core::app_settings::load();
            assert_eq!(after.multiplayer_cores, file_before.multiplayer_cores, "a Member wrote nothing");
            assert_eq!(after.default_agent, file_before.default_agent, "not even the ungated key");
            assert!(crate::docs::cores::is_on("markdown") && !crate::docs::cores::is_on("any-file"));

            let r = handle_settings_update_as(br#"{"multiplayerCores":{"word":true}}"#, SettingsActor::Owner, "owner-token");
            assert!(r.status.starts_with("400"), "{}", r.body);
            assert!(r.body.contains("multiplayerCores.word: no such core (markdown, text, any-file, board, slides, timeline, fab, blend, cad)"), "{}", r.body);

            // An ordinary write answers exactly as before (no report key).
            let r = handle_settings_update_as(br#"{"defaultAgent":"codex"}"#, SettingsActor::Owner, "owner-token");
            assert_eq!(r.status, "200 OK", "{}", r.body);
            assert!(!r.body.contains("multiplayerCoresReport"), "{}", r.body);

            let r = handle_settings_reset_as(SettingsActor::Owner, "owner-token");
            assert_eq!(r.status, "200 OK", "{}", r.body);
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v["multiplayerCoresReport"]["changed"].as_array().expect("changed").len(), 2, "{v}");
            assert!(!crate::docs::cores::any_on(), "reset turns every core off");
            crate::docs::cores::tests::all_off();
        });
    }

}

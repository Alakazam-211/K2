//! Daemon-side `/cli/push/*` routes + the C4 dispatch triggers —
//! Companion C4 (prd-companion-v2 §4; feedback PRD §8.4 Option B).
//!
//! Registration: the companion upserts its device on every app launch
//! (`register-device`, keyed by a stable deviceId — which also absorbs
//! APNs/FCM token rotation) and removes it when the user toggles push
//! off (`unregister-device`). Both are JSON-bodied POSTs dispatched by
//! an isolated arm in `routes::dispatcher` (token_ok auth — ANY authed
//! user: owner or connect-user; the arm resolves the acting username
//! from the session token, NEVER the request body — the D3
//! discipline — and passes it here for attribution). GETs on these
//! paths 405 through `crate::cli::dispatch`
//! (feedback_post_only_route_guards house rule).
//!
//! Dispatch: [`notify_feedback_created`] / [`notify_project_message_created`]
//! are called next to the existing `/events` emits in feedback_routes /
//! project_group_routes. They build a CONTENT-FREE [`PushEvent`] (§4.5
//! invariant: generic title + attribution line + IDs only — ask/message
//! TEXT never rides APNs/FCM) and hand it to the process-wide
//! [`k2_core::push::K2Cloud`] adapter on a detached thread
//! (fire-and-forget, the PushTarget contract — no retry, no queue;
//! failures are logged). When no gateway URL + token is configured the
//! adapter is never constructed and every notify is a no-op: DORMANT —
//! the shipped-but-inactive state until the relay gateway deploys.
//! V1 fans out to ALL registered devices (per-user subscriptions
//! later).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::cli_response::CliResponse;
use k2_core::push::{K2Cloud, PushEvent, PushTarget};
use k2_core::push::budget;
use k2_core::{cli_name, push_devices};

// ── Route dispatch ────────────────────────────────────────────────────

/// `GET /cli/push/device?deviceId=<id>`: read one device's stored
/// choices back (0.46.1 previews). The dispatcher resolves the caller
/// from the token, like the POSTs.
pub const DEVICE_PATH: &str = "/cli/push/device";

/// prd-e2e-push-v1 §4a: `GET /cli/push/devices` — every phone with its E2E
/// state (owner only; never a vendor token, key or PSK).
pub const DEVICES_PATH: &str = "/cli/push/devices";
/// `GET /cli/push/e2e` reads the server switch `pushE2E`; `POST` sets it
/// (owner only).
pub const E2E_PATH: &str = "/cli/push/e2e";
/// `POST /cli/push/device/e2e` — the owner's per-device override
/// (`off` | `sealed` | `default`).
pub const DEVICE_E2E_PATH: &str = "/cli/push/device/e2e";
/// `GET /cli/push/log[?device=<id>]` — the last
/// [`k2_core::push::attempts::RING_CAP`] push attempts, one per device per
/// relay call (0.46.3, for the phone team's e2e push tests). Owner only,
/// read-only, memory only: never content, titles, names, conversation ids
/// or tokens.
pub const LOG_PATH: &str = "/cli/push/log";
/// `POST /cli/push/device/remove {"deviceId"}` — the owner or an Admin
/// removes one registered phone (0.46.7, K4): a stale row the phone itself
/// will never unregister (an old id, a lost phone). `k2 push device remove`.
pub const DEVICE_REMOVE_PATH: &str = "/cli/push/device/remove";

/// Push-domain GET dispatch. The mutations are POST-only — reached
/// via the GET chain they answer an explicit 405. [`DEVICE_PATH`] needs
/// the caller's login, which only the dispatcher's push arm resolves, so
/// this chain (no caller) refuses it. Returns `None` if the path isn't a
/// push-domain route.
pub fn dispatch(path: &str, _params: &HashMap<String, String>) -> Option<CliResponse> {
    match path {
        "/cli/push/register-device" | "/cli/push/unregister-device" | DEVICE_E2E_PATH | DEVICE_REMOVE_PATH => {
            Some(CliResponse::method_not_allowed())
        }
        DEVICES_PATH | E2E_PATH | LOG_PATH => Some(owner_only()),
        DEVICE_PATH => Some(CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: serde_json::json!({ "error": "a login token is required" }).to_string(),
        }),
        _ => None,
    }
}

/// Dispatch a `/cli/push/*` POST body to its handler. `username` is
/// the daemon-resolved authed actor (`"owner"` | a connect-user name)
/// — resolved by the dispatcher arm from the session token, never
/// from the body. Unknown paths 404 (mirrors `dispatch_unit6_post`);
/// the GET-only [`DEVICE_PATH`] answers 405.
pub fn dispatch_post(path: &str, body: &[u8], username: &str) -> CliResponse {
    dispatch_post_for_session(path, body, username, None)
}

/// [`dispatch_post`] with the caller's Connect login session (0.46.3):
/// `session_sid` is `connect_users::session_sid(<caller token>)` for a
/// Connect session, `None` for the owner token. register-device links the
/// device to it, so the registration ends when that login ends (logout,
/// revoke, expiry). Resolved by the dispatcher, never from the body.
pub fn dispatch_post_for_session(
    path: &str,
    body: &[u8],
    username: &str,
    session_sid: Option<&str>,
) -> CliResponse {
    dispatch_post_ctx(
        path,
        body,
        username,
        &PushCallCtx { session_sid, owner: username == k2_core::notify_prefs::OWNER, via_web: false },
    )
}

/// What the dispatcher resolved about a `/cli/push/*` POST caller (never
/// from the body).
#[derive(Debug, Clone, Copy, Default)]
pub struct PushCallCtx<'a> {
    /// The caller's Connect login session (`cu_…`), `None` for the owner token.
    pub session_sid: Option<&'a str>,
    /// The owner token or an Owner login (the E2E switch + override).
    pub owner: bool,
    /// The request came through the hosted web path (the Cloudflare
    /// Worker's markers): a push key must not (V15).
    pub via_web: bool,
}

/// [`dispatch_post_for_session`] with the full caller context.
pub fn dispatch_post_ctx(path: &str, body: &[u8], username: &str, ctx: &PushCallCtx) -> CliResponse {
    match path {
        "/cli/push/register-device" => handle_register(body, username, ctx),
        "/cli/push/unregister-device" => handle_unregister(body, username),
        E2E_PATH if !ctx.owner => owner_only(),
        E2E_PATH => handle_set_mode(body),
        DEVICE_E2E_PATH if !ctx.owner => owner_only(),
        DEVICE_E2E_PATH => handle_set_override(body),
        DEVICE_REMOVE_PATH if !(ctx.owner || is_admin_login(username)) => admin_only(),
        DEVICE_REMOVE_PATH => handle_owner_remove(body),
        DEVICE_PATH | DEVICES_PATH | LOG_PATH => CliResponse::method_not_allowed(),
        _ => CliResponse::not_found(),
    }
}

/// The owner token or an Admin+ Connect login.
fn is_admin_login(username: &str) -> bool {
    username == k2_core::notify_prefs::OWNER
        || k2_core::connect_users::role_for_user(username).is_some_and(|r| r >= k2_core::connect_users::Role::Admin)
}

fn admin_only() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "admin_only", "hint": "removing another phone is for the server owner or an Admin" },
        })
        .to_string(),
    }
}

fn owner_only() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "owner_only", "hint": "encrypted push settings are the server owner's" },
        })
        .to_string(),
    }
}

/// The owner's server-wide preview switch (`pushMessagePreviews`, default
/// on). Off = no device gets message text, whatever it chose.
pub(crate) fn previews_allowed() -> bool {
    k2_core::app_settings::load().push_message_previews
}

/// A device row as the push routes answer it: the stored row (camelCase,
/// `previews` = this device's own choice) plus `previewsAllowed` (the
/// server master switch) and `ok: true`. The phone greys out its toggle
/// ("Turned off by the server owner") when `previewsAllowed` is false.
fn device_reply(device: &push_devices::PushDevice) -> CliResponse {
    let mut v = serde_json::to_value(device).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(map) = v.as_object_mut() {
        // prd-e2e-push-v1 (V14): the vendor token never comes back (the
        // phone has it; an Admin reading another person's phone must not).
        map.remove("token");
        // 0.46.17: whether a PushKit VoIP token is stored (its ring goes to
        // CallKit). Never the token (`voip_token` is not serialized).
        map.insert("voip".to_string(), serde_json::json!(device.voip_token.is_some()));
        // The phone's E2E state (§7.1), or null with no key.
        map.insert("e2e".to_string(), e2e_reply(&device.device_id));
        map.insert("ok".to_string(), serde_json::json!(true));
        map.insert("previewsAllowed".to_string(), serde_json::json!(previews_allowed()));
        // 0.46.1: pushes carry `badgeKey` instead of the person's name; the
        // phone matches it to this login (a phone may hold two accounts on
        // one host). Stable for the person on this server.
        map.insert(
            "badgeKey".to_string(),
            serde_json::json!(k2_core::read_state::badge_key_for_shared(&device.username)),
        );
        // 0.46.3: true when the registration is tied to a Connect login
        // (it ends when that login signs out, is revoked or expires);
        // false for the owner token or a row from before 0.46.3.
        let linked = push_devices::device_session_sid(&device.device_id)
            .map(|s| s.is_some())
            .unwrap_or(false);
        map.insert("sessionLinked".to_string(), serde_json::json!(linked));
    }
    CliResponse::ok_json(v.to_string())
}

/// Stable usage-error shape (code `usage` → CLI exit 2; the
/// feedback_routes idiom).
fn usage_error(hint: impl std::fmt::Display) -> CliResponse {
    CliResponse {
        status: "400 Bad Request",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "usage", "hint": hint.to_string() },
        })
        .to_string(),
    }
}

/// `POST /cli/push/register-device` body.
#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RegisterBody {
    device_id: String,
    platform: String,
    token: String,
    /// Thread push message previews on this phone (0.46.1). Absent =
    /// keep the stored value (an older phone); a new device then reads
    /// as on. Anything but a JSON bool is a usage error.
    previews: Option<bool>,
    /// prd-e2e-push-v1 §7.1: the phone's push key + PSK. ABSENT keeps the
    /// stored key (an old app; only if the login is unchanged), `null`
    /// deletes it, an object stores it. A double `Option` tells absent
    /// from `null` (V14).
    #[serde(deserialize_with = "double_option")]
    e2e: Option<Option<serde_json::Value>>,
    /// 0.46.17: the phone's PushKit VoIP token (exactly 64-200 hex
    /// characters, either case, as the relay checks it; `apns` only). A DM
    /// call's ring goes to it (CallKit); every other push stays on `token`.
    /// Every register states it: absent, `null` or `""` clears it, so an
    /// older build or the flag off never gets a VoIP push it can't report.
    voip_token: Option<String>,
}

/// `Some(None)` for an explicit `null`, `Some(Some(v))` for a value; an
/// absent field never calls this (the container `default` gives `None`).
fn double_option<'de, D>(d: D) -> Result<Option<Option<serde_json::Value>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    Ok(Some(Option::<serde_json::Value>::deserialize(d)?))
}

/// Handler for `POST /cli/push/register-device` — upsert keyed by
/// deviceId (re-sent every app launch; rotation lands for free). The
/// reply is the stored row plus `previewsAllowed` ([`device_reply`]).
///
/// 0.46.3: the row is linked to the caller's login session
/// (`session_sid`); when that login ends the row goes. Every register
/// re-links, so the phone's per-launch register follows a new login.
///
/// prd-e2e-push-v1 §7.1: `e2e` registers the phone's key; refused with
/// `400 e2e_needs_direct_path` through the hosted web path (V15). A
/// register that changes the login drops the old key (V12).
fn handle_register(body: &[u8], username: &str, ctx: &PushCallCtx) -> CliResponse {
    let b: RegisterBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return usage_error(format!("invalid JSON body: {e}")),
    };
    let change = match b.e2e {
        None => k2_core::push_device_keys::E2eChange::Keep,
        Some(None) => k2_core::push_device_keys::E2eChange::Delete,
        Some(Some(v)) => {
            if ctx.via_web {
                return CliResponse {
                    status: "400 Bad Request",
                    content_type: "application/json",
                    body: serde_json::json!({
                        "ok": false,
                        "error": {
                            "code": "e2e_needs_direct_path",
                            "hint": "register the push key over https://<label>.k2.dev or the LAN, not the hosted web path",
                        },
                    })
                    .to_string(),
                };
            }
            let reg: k2_core::push_device_keys::E2eRegistration = match serde_json::from_value(v) {
                Ok(r) => r,
                Err(e) => return usage_error(format!("e2e: {e}")),
            };
            match k2_core::push_device_keys::validate(&reg) {
                Ok(k) => k2_core::push_device_keys::E2eChange::Set(k),
                Err(e) => return usage_error(e),
            }
        }
    };
    let voip = match push_devices::validate_voip_token(&b.platform, b.voip_token.as_deref()) {
        Ok(v) => v,
        Err(e) => return usage_error(e),
    };
    match push_devices::upsert_device_voip(
        &b.device_id,
        &b.platform,
        &b.token,
        username,
        b.previews,
        ctx.session_sid,
        change,
        voip,
    ) {
        Ok(device) => device_reply(&device),
        Err(e) => usage_error(e),
    }
}

/// True when this daemon may send sealed pushes now: per-daemon path up and
/// the relay advertised `s1`. `false` under test (no gateway there).
pub(crate) fn sealed_ready() -> bool {
    current_config().is_some_and(|c| c.sealed_ready(unix_now()))
}

/// push-e2e-v2: format-2 blobs may go now (sealed ready, relay `s2`).
fn sealed_v2_ready(now: i64) -> bool {
    current_config().is_some_and(|c| c.sealed_v2_ready(now))
}

/// The `e2e` object of a device reply (§7.1), or `null` without a key.
/// Never the public key or PSK; only `keyId`.
pub(crate) fn e2e_reply(device_id: &str) -> serde_json::Value {
    e2e_reply_with(device_id, k2_core::push::e2e::server_mode(), sealed_ready(), unix_now())
}

fn e2e_reply_with(
    device_id: &str,
    mode: k2_core::push::e2e::PushE2eMode,
    sealed_ok: bool,
    now: i64,
) -> serde_json::Value {
    use k2_core::push::e2e;
    let st = match k2_core::push_device_keys::state(device_id) {
        Ok(s) => s,
        Err(e) => {
            k2_core::log_debug!("[push] e2e state read failed: {e}");
            return serde_json::Value::Null;
        }
    };
    let Some(key) = st.key else {
        return serde_json::Value::Null;
    };
    let eff = e2e::effective(mode, st.override_);
    let active = e2e::lane(eff, key.is_active(now), sealed_ok) == e2e::Lane::Sealed;
    // push-e2e-v2 (0.46.7): the format this phone gets now. `v` echoes
    // what it registered; `format` and the byte counts are what it will
    // be sent (2 only for a `v: 2` phone on an `s2` relay).
    let format = key.format(sealed_ok && sealed_v2_ready(now));
    serde_json::json!({
        "v": key.v,
        "format": format.number(),
        "keyId": key.key_id,
        "suite": key.suite,
        "active": active,
        "enforce": e2e::enforce(mode, st.override_),
        "mode": mode.as_wire(),
        "override": st.override_.map(|o| o.as_wire()),
        "expiresAt": key.expires_at,
        "rotateAfter": key.rotate_after(),
        "alertBytes": format.pad_len(k2_core::push::seal::SealKind::Alert),
        "nudgeBytes": format.pad_len(k2_core::push::seal::SealKind::Nudge),
    })
}

/// The Settings / `k2 push devices` label for one phone (§4a).
fn e2e_label(st: &k2_core::push_device_keys::DeviceE2e, mode: k2_core::push::e2e::PushE2eMode, sealed_ok: bool, now: i64) -> &'static str {
    use k2_core::push::e2e;
    let Some(key) = st.key.as_ref() else { return "Update app" };
    if !key.is_active(now) {
        return "Key expired (reopen the app)";
    }
    if st.override_ == Some(k2_core::push_device_keys::DeviceOverride::Off) {
        return "Not encrypted (override)";
    }
    match e2e::effective(mode, st.override_) {
        e2e::Effective::Off => "Not encrypted (switch off)",
        _ if !sealed_ok => "Encrypted when the relay is ready",
        _ => "Encrypted",
    }
}

/// `GET /cli/push/devices` and `GET /cli/push/e2e` (owner only).
pub fn handle_owner_get(path: &str, owner: bool) -> CliResponse {
    if !owner {
        return owner_only();
    }
    let mode = k2_core::push::e2e::server_mode();
    let sealed_ok = sealed_ready();
    let now = unix_now();
    match path {
        E2E_PATH => CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "mode": mode.as_wire(),
                "modes": k2_core::push::e2e::PUSH_E2E_MODES,
                "relaySealed": sealed_ok,
            })
            .to_string(),
        ),
        DEVICES_PATH => {
            let devices = match push_devices::list_devices() {
                Ok(d) => d,
                Err(e) => return usage_error(e),
            };
            let rows: Vec<serde_json::Value> = devices
                .iter()
                .map(|d| {
                    let st = k2_core::push_device_keys::state(&d.device_id).unwrap_or_default();
                    serde_json::json!({
                        "deviceId": d.device_id,
                        "platform": d.platform,
                        "username": d.username,
                        "createdAt": d.created_at,
                        "lastSeenAt": d.last_seen_at,
                        "previews": d.previews,
                        // K5 (0.46.7): two rows with one fingerprint hold
                        // one vendor token (a duplicate). Never the token.
                        "tokenFingerprint": push_devices::token_fingerprint(&d.token),
                        // 0.46.17: a PushKit VoIP token is stored (never the token).
                        "voip": d.voip_token.is_some(),
                        "status": e2e_label(&st, mode, sealed_ok, now),
                        "e2e": e2e_reply_with(&d.device_id, mode, sealed_ok, now),
                    })
                })
                .collect();
            CliResponse::ok_json(
                serde_json::json!({ "ok": true, "mode": mode.as_wire(), "relaySealed": sealed_ok, "devices": rows })
                    .to_string(),
            )
        }
        _ => CliResponse::not_found(),
    }
}

/// `GET /cli/push/log` (owner only): the attempt ring and (0.46.9) the
/// device-change ring (`events`: every push device registration added,
/// changed or removed, K2 Companion's and Apps' own phone apps', with the
/// reason), each oldest first; `device` (or `deviceId`) keeps one phone's,
/// matched on the first 8 characters of its id.
pub fn handle_log_get(params: &HashMap<String, String>, owner: bool) -> CliResponse {
    if !owner {
        return owner_only();
    }
    let device = params.get("device").or_else(|| params.get("deviceId")).map(|d| d.trim()).filter(|d| !d.is_empty());
    let attempts = k2_core::push::attempts::recent(device);
    let events = k2_core::push::device_log::recent(device);
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "cap": k2_core::push::attempts::RING_CAP,
            "eventsCap": k2_core::push::device_log::RING_CAP,
            "device": device.map(k2_core::push::attempts::short),
            "attempts": attempts,
            "events": events,
        })
        .to_string(),
    )
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct ModeBody {
    mode: String,
}

/// `POST /cli/push/e2e {"mode": "off"|"sealed-when-supported"|"sealed-only"}`.
/// `off` is the instant rollback: the next dispatch takes today's path.
fn handle_set_mode(body: &[u8]) -> CliResponse {
    let b: ModeBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return usage_error(format!("invalid JSON body: {e}")),
    };
    let Some(mode) = k2_core::push::e2e::PushE2eMode::from_wire(&b.mode) else {
        return usage_error(format!(
            "mode must be one of {} (got '{}')",
            k2_core::push::e2e::PUSH_E2E_MODES.join("|"),
            b.mode
        ));
    };
    match k2_core::app_settings::update(serde_json::json!({ "pushE2E": mode.as_wire() })) {
        Ok(_) => CliResponse::ok_json(serde_json::json!({ "ok": true, "mode": mode.as_wire() }).to_string()),
        Err(e) => usage_error(e),
    }
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct OverrideBody {
    device_id: String,
    mode: String,
}

/// `POST /cli/push/device/e2e {"deviceId", "mode": "off"|"sealed"|"default"}`.
fn handle_set_override(body: &[u8]) -> CliResponse {
    let b: OverrideBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return usage_error(format!("invalid JSON body: {e}")),
    };
    if b.device_id.trim().is_empty() {
        return usage_error("missing 'deviceId'");
    }
    let value = match b.mode.trim() {
        "default" => None,
        m => match k2_core::push_device_keys::DeviceOverride::from_wire(m) {
            Some(o) => Some(o),
            None => return usage_error(format!("mode must be one of off|sealed|default (got '{}')", b.mode)),
        },
    };
    match k2_core::push_device_keys::set_override(&b.device_id, value) {
        Ok(true) => CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "deviceId": b.device_id.trim(),
                "override": value.map(|o| o.as_wire()),
            })
            .to_string(),
        ),
        Ok(false) => CliResponse {
            status: "404 Not Found",
            content_type: "application/json",
            body: serde_json::json!({
                "ok": false,
                "error": { "code": "not_found", "hint": "no such device" },
            })
            .to_string(),
        },
        Err(e) => usage_error(e),
    }
}

/// The Thread coalescer's budget split (prd-e2e-push-v1 §4, V9): today's
/// previews split for legacy phones, plus how many phones go sealed or
/// `sealed-only` generic.
pub(crate) fn thread_lane_split(devices: &[push_devices::PushDevice]) -> crate::thread_push::PreviewSplit {
    let cfg = current_config();
    let plan = K2Cloud::plan_device_lanes(
        cfg.as_ref(),
        devices,
        k2_core::push::e2e::server_mode(),
        unix_now(),
    );
    let on = plan.legacy.iter().filter(|d| d.previews).count();
    crate::thread_push::PreviewSplit {
        on,
        off: plan.legacy.len() - on,
        sealed: plan.sealed.len(),
        generic: plan.generic.len(),
    }
}

/// Handler for `GET /cli/push/device?deviceId=<id>`: the device's stored
/// row (`previews`) and the server's `previewsAllowed`. Same rule as
/// unregister (TP12): only the device's own person or an Admin+ sees it;
/// anyone else gets the same 404 as an unknown id (no oracle).
pub fn handle_device_get(params: &HashMap<String, String>, username: &str) -> CliResponse {
    let id = params.get("deviceId").or_else(|| params.get("device_id")).map(|s| s.trim()).unwrap_or("");
    if id.is_empty() {
        return usage_error("missing 'deviceId'");
    }
    let row = match push_devices::get_device(id) {
        Ok(r) => r,
        Err(e) => return usage_error(e),
    };
    let not_found = || CliResponse {
        status: "404 Not Found",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "not_found", "hint": "no such device for this login" },
        })
        .to_string(),
    };
    let Some(row) = row else {
        return not_found();
    };
    if !may_manage_device(&row, username) {
        return not_found();
    }
    device_reply(&row)
}

/// TP12: the device's own person (its login, or a login of the same
/// person) or an Admin+.
fn may_manage_device(row: &push_devices::PushDevice, username: &str) -> bool {
    let is_admin = username == k2_core::notify_prefs::OWNER
        || k2_core::connect_users::role_for_user(username)
            .is_some_and(|r| r >= k2_core::connect_users::Role::Admin);
    if is_admin {
        return true;
    }
    match k2_core::notify_prefs::People::load() {
        Ok(people) => people.person_key(&row.username) == people.person_key(username),
        Err(_) => row.username == username,
    }
}

/// `POST /cli/push/unregister-device` body.
#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct UnregisterBody {
    device_id: String,
}

/// Handler for `POST /cli/push/unregister-device`. Removing an
/// already-gone device is a fine no-op (`removed:false`) — the
/// companion's Settings toggle fires blind.
///
/// TP12: only the device's own person (its login, or a login that maps to
/// the same person key) or an Admin+ may remove it. Anyone else gets the
/// same `removed:false` as a miss — no oracle for device ids.
fn handle_unregister(body: &[u8], username: &str) -> CliResponse {
    let b: UnregisterBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return usage_error(format!("invalid JSON body: {e}")),
    };
    if b.device_id.trim().is_empty() {
        return usage_error("missing 'deviceId'");
    }
    let row = match push_devices::list_devices() {
        Ok(all) => all.into_iter().find(|d| d.device_id == b.device_id.trim()),
        Err(e) => return usage_error(e),
    };
    let Some(row) = row else {
        return CliResponse::ok_json(serde_json::json!({ "ok": true, "removed": false }).to_string());
    };
    let people = match k2_core::notify_prefs::People::load() {
        Ok(p) => p,
        Err(e) => return usage_error(e),
    };
    let is_admin = username == k2_core::notify_prefs::OWNER
        || k2_core::connect_users::role_for_user(username)
            .is_some_and(|r| r >= k2_core::connect_users::Role::Admin);
    let own = people.person_key(&row.username) == people.person_key(username);
    if !is_admin && !own {
        return CliResponse::ok_json(serde_json::json!({ "ok": true, "removed": false }).to_string());
    }
    match push_devices::remove_device_because(&b.device_id, k2_core::push::device_log::Reason::PhoneOff) {
        Ok(removed) => CliResponse::ok_json(
            serde_json::json!({ "ok": true, "removed": removed }).to_string(),
        ),
        Err(e) => usage_error(e),
    }
}

/// Handler for `POST /cli/push/device/remove` (owner or Admin; K4): drop
/// one phone's registration and its push key. Unlike the phone's own
/// unregister, an unknown id is a loud 404 (the owner typed it).
fn handle_owner_remove(body: &[u8]) -> CliResponse {
    let b: UnregisterBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return usage_error(format!("invalid JSON body: {e}")),
    };
    let id = b.device_id.trim();
    if id.is_empty() {
        return usage_error("missing 'deviceId'");
    }
    // 0.46.9: the delete logs its own `[push] device remove
    // reason=owner_remove` line.
    match push_devices::remove_device_because(id, k2_core::push::device_log::Reason::OwnerRemove) {
        Ok(true) => {
            CliResponse::ok_json(serde_json::json!({ "ok": true, "deviceId": id, "removed": true }).to_string())
        }
        Ok(false) => CliResponse {
            status: "404 Not Found",
            content_type: "application/json",
            body: serde_json::json!({
                "ok": false,
                "error": { "code": "not_found", "hint": concat!("no such device (", cli_name!(), " push devices lists them)") },
            })
            .to_string(),
        },
        Err(e) => usage_error(e),
    }
}

// ── Dispatch triggers (V1) ────────────────────────────────────────────

/// `feedback:created` → mobile push. Called next to the
/// `HookEvent::FeedbackCreated` emit in `feedback_routes::handle_create`.
/// When `assignees` is non-empty, only those usernames' devices receive
/// the push; empty = fan out to everyone on the server (legacy).
pub fn notify_feedback_created(agent_name: &str, feedback_id: &str, assignees: &[String]) {
    dispatch_push(PushEvent::FeedbackCreated {
        agent_name: agent_name.to_string(),
        feedback_id: feedback_id.to_string(),
        assignees: assignees.to_vec(),
    });
}

/// Ticket thread reply → mobile push to assignees (or everyone if
/// unassigned). Content-free: ticket id only.
pub fn notify_feedback_commented(feedback_id: &str, assignees: &[String]) {
    dispatch_push(PushEvent::FeedbackCommented {
        feedback_id: feedback_id.to_string(),
        assignees: assignees.to_vec(),
    });
}

/// `project-group:message-created` → one mobile push per PERSON
/// (thread-read-v1, 0.46.1), called next to the
/// `ProjectGroupMessageCreated` emit in `project_group_routes`:
/// - never to the author's own person (`author_person`: the poster's
///   person key, `None` for an agent's line). Before 0.46.1 only the owner
///   was skipped, so a Connect user's own post buzzed their own phone;
/// - never to a person who muted the chat;
/// - only to people whose server bell is on, removed/disabled logins never;
/// - each carries that person's `badgeKey` (never their name) and `unreadTotal` /
///   `waitingTotal` (strings), and the post's `seq`, so a phone can clear
///   it once it's read.
/// - project-chat-thread-v1: coalesced as a Thread's lines are, with a
///   preview of the latest line when the owner's switch and the phone allow.
pub fn notify_project_message_created(
    project_name: &str,
    group_id: &str,
    msg: &k2_core::project_groups::ProjectGroupMessage,
    author_person: Option<&str>,
) {
    if airgap_blocks() {
        note_airgap_drop();
        return;
    }
    // project-chat-thread-v1 (P6): through the Thread coalescer (one window
    // per project and person, previews under the owner's switch and each
    // phone's choice, viewing quiets it), with this audience.
    debug_assert_eq!(msg.group_id, group_id);
    crate::thread_push::on_project_line(project_name, msg, author_person);
}

/// Who gets a project chat push: (person, their device logins, their
/// totals now), bell-filtered, author and muted people left out.
pub(crate) fn project_recipients(
    group_id: &str,
    author_person: Option<&str>,
) -> Vec<(String, Vec<String>, k2_core::read_state::Totals)> {
    let people = match k2_core::notify_prefs::People::load() {
        Ok(p) => p,
        Err(e) => {
            k2_core::log_debug!("[push] people load failed: {e}");
            return Vec::new();
        }
    };
    let devices = push_devices::list_devices().unwrap_or_default();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let prefs = if k2_core::notify_prefs::tables_exist(&conn) {
        k2_core::notify_prefs::PrefsSnapshot::load(&conn).unwrap_or_default()
    } else {
        k2_core::notify_prefs::PrefsSnapshot::default()
    };
    let read_ready = k2_core::read_state::tables_exist(&conn);
    let now = k2_core::read_state::now_secs();
    let mut out = Vec::new();
    for (person, group) in group_by_person(&people, k2_core::notify_prefs::bell_allowed_devices(&people, &prefs, devices)) {
        if author_person == Some(person.as_str()) {
            continue;
        }
        let mut totals = k2_core::read_state::Totals::default();
        if read_ready {
            match k2_core::read_state::is_muted(&conn, &person, k2_core::read_state::KIND_PROJECT, group_id, now) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => k2_core::log_debug!("[push] mute check for {person}: {e}"),
            }
            let p = k2_core::read_state::Person::of_login(&people, &person);
            match k2_core::read_state::totals(&conn, &p, now) {
                Ok(t) => totals = t,
                Err(e) => k2_core::log_debug!("[push] totals for {person}: {e}"),
            }
        }
        let mut logins: Vec<String> = group.into_iter().map(|d| d.username).collect();
        logins.sort();
        logins.dedup();
        out.push((person, logins, totals));
    }
    out
}

/// Take one call from the badge budget (thread-read-v1): its own bucket,
/// never the Thread or ticket/project one. Dormant/test: always granted.
pub(crate) fn take_badge_budget(now: Instant) -> bool {
    #[cfg(test)]
    {
        let _ = now;
        true
    }
    #[cfg(not(test))]
    {
        if current_cloud().is_none() {
            return true;
        }
        budget::global().try_take(budget::BudgetClass::Badge, budget::BADGE_PER_HOUR, now)
    }
}

/// True when pushes go out on the per-daemon relay path (a paired tunnel):
/// the only path the relay takes a silent badge push on.
pub(crate) fn per_daemon_path() -> bool {
    current_config().is_some_and(|c| c.tunnel.is_some())
}

/// Send one silent badge push to one person's devices. Air-gap is checked
/// again here; a relay refusal (429 included) is logged and dropped,
/// never retried: the next badge push carries the full totals.
pub(crate) fn deliver_badge(event: PushEvent) {
    if airgap_blocks() {
        note_airgap_drop();
        return;
    }
    #[cfg(test)]
    {
        test_push_capture::capture(&event);
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return;
        };
        let PushEvent::Badge(b) = &event else {
            return;
        };
        let principal = b.principal.clone();
        let logins = b.device_usernames.clone();
        std::thread::spawn(move || {
            let devices = push_devices::list_devices_for_usernames(&logins).unwrap_or_default();
            if let Err(e) = cloud.dispatch_rechecked(&event, &k2_core::read_state::badge_key_for_shared(&principal), &devices) {
                k2_core::log_debug!("[push] badge dispatch dropped ({}): {e}", cloud.label());
            }
        });
    }
}

/// Sew chat S30: an agent's post waits in the chat approval queue → push to
/// the people who may approve. CONTENT-FREE: agent name + `out_…` id only,
/// never the body, channel or person it's for.
pub fn notify_chat_approval_requested(agent_name: &str, outbox_id: &str, approvers: &[String]) {
    dispatch_push(PushEvent::ChatApprovalRequested {
        agent_name: agent_name.to_string(),
        outbox_id: outbox_id.to_string(),
        approvers: approvers.to_vec(),
    });
}

/// Remote desktop (prd-remote-desktop-tab-v1 S15, P3): the desktop was
/// turned on or off, its policy changed, a grant was made, or someone
/// started watching → a push to every paired phone of an Owner login.
/// `owners` is the Owner logins' names; empty = nobody. `line` is K2's own
/// sentence (who and what; never a frame or a keystroke).
pub fn notify_desktop(kind_id: &str, line: &str, owners: Vec<String>) {
    dispatch_push(PushEvent::DesktopNotice { line: line.to_string(), kind_id: kind_id.to_string(), owners });
}

/// DM calls (prd-home-people-channels-v1 §11a.3, S14): one person's ring,
/// or the missed / ended push that replaces it. Its own budget
/// ([`budget::BudgetClass::Call`]), so a ring never waits behind Thread or
/// badge pushes; over it, the push is dropped (never queued).
pub fn notify_call(push: k2_core::push::CallPush) {
    let event = PushEvent::Call(push);
    if airgap_blocks() {
        note_airgap_drop();
        return;
    }
    if !budget::global().try_take(budget::BudgetClass::Call, budget::CALL_PER_HOUR, Instant::now()) {
        note_budget_drop(budget::BudgetClass::Call);
        return;
    }
    #[cfg(test)]
    {
        test_push_capture::capture(&event);
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return;
        };
        let PushEvent::Call(c) = &event else {
            return;
        };
        let principal = c.principal.clone();
        let logins = c.device_usernames.clone();
        std::thread::spawn(move || {
            let devices = push_devices::list_devices_for_usernames(&logins).unwrap_or_default();
            if let Err(e) = cloud.dispatch_rechecked(&event, &k2_core::read_state::badge_key_for_shared(&principal), &devices) {
                k2_core::log_debug!("[push] call dispatch failed ({}): {e}", cloud.label());
            }
        });
    }
}

/// The gateway calls one Home chat push makes to these phones
/// (prd-home-chat-pushes-v1 HC-19): one for the generic lane (the legacy
/// lane goes generic for this kind, HC-8) and one per seal format. A
/// phone's own previews choice rides inside its blob, so it costs nothing.
pub(crate) fn home_chat_calls(devices: &[push_devices::PushDevice]) -> usize {
    let cfg = current_config();
    let plan = K2Cloud::plan_device_lanes(cfg.as_ref(), devices, k2_core::push::e2e::server_mode(), unix_now());
    let mut formats: Vec<k2_core::push::seal::Format> = plan.sealed.iter().map(|d| d.format).collect();
    formats.sort();
    formats.dedup();
    usize::from(!plan.legacy.is_empty() || !plan.generic.is_empty()) + formats.len()
}

/// Take `calls` from the Home chat bucket (HC-19: 120 an hour, 10 on the
/// shared token), all or nothing. Dormant/test: always granted.
pub(crate) fn take_home_chat_budget(now: Instant, calls: usize) -> bool {
    #[cfg(test)]
    {
        let _ = (now, calls);
        true
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return true;
        };
        let per_hour = if cloud.config().tunnel.is_some() { budget::HOME_CHAT_PER_HOUR } else { budget::HOME_CHAT_PER_HOUR_SHARED };
        let ok = budget::global().try_take_n(budget::BudgetClass::HomeChat, per_hour, now, calls.max(1));
        if !ok {
            note_budget_drop(budget::BudgetClass::HomeChat);
        }
        ok
    }
}

/// Send one Home chat push (prd-home-chat-pushes-v1 §5) to one person's
/// phones: air-gap is checked again, the badge path notes the alert (so a
/// later read clears it, HC-11), then a detached send. The coalescer took
/// the budget. Test: the capture sink. Never logs text (HC-21): an error
/// line carries the dispatch error class only.
pub(crate) fn deliver_home_chat(event: PushEvent) {
    if airgap_blocks() {
        note_airgap_drop();
        return;
    }
    crate::badge_push::alert_sent(&event);
    #[cfg(test)]
    {
        test_push_capture::capture(&event);
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return;
        };
        let PushEvent::HomeChat(h) = &event else {
            return;
        };
        let principal = h.principal.clone();
        let logins = h.device_usernames.clone();
        std::thread::spawn(move || {
            let devices = home_chat_phones(push_devices::list_devices_for_usernames(&logins).unwrap_or_default());
            if let Err(e) = cloud.dispatch_rechecked(&event, &k2_core::read_state::badge_key_for_shared(&principal), &devices) {
                k2_core::log_debug!("[push] home chat dispatch failed ({}): {}", cloud.label(), push_error_class(&e));
            }
        });
    }
}

/// 0.46.19: the phones a Home chat push goes to: every registered phone but
/// one whose sign-in is a phone paired from the owner token without this
/// computer's own check (Home chat refuses that phone, so its pushes stop
/// too, until the person pairs it again from their own sign-in).
pub(crate) fn home_chat_phones(devices: Vec<push_devices::PushDevice>) -> Vec<push_devices::PushDevice> {
    devices
        .into_iter()
        .filter(|d| {
            !push_devices::device_session_sid(&d.device_id)
                .ok()
                .flatten()
                .is_some_and(|sid| k2_core::connect_users::device_sid_needs_own_pairing(&sid))
        })
        .collect()
}

/// A dispatch error as a log line may hold it: its class and status, never
/// a relay body.
#[cfg_attr(test, allow(dead_code))]
fn push_error_class(e: &k2_core::push::PushError) -> String {
    match e {
        k2_core::push::PushError::Remote { status, .. } => format!("relay HTTP {status}"),
        other => {
            let s = other.to_string();
            s.chars().take(80).collect()
        }
    }
}

/// How long a resolved gateway config is reused before it is read again
/// (settings JSON + `tunnel.json`, maybe the token vault). Short, so a
/// pairing or a settings change applies without a restart.
const CONFIG_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// The push gateway as configured NOW (TP6): a paired tunnel defaults to
/// `https://push.k2.dev` with per-daemon auth; the env/settings URL and
/// shared token still override and back it up. `None` = DORMANT.
/// Cached for [`CONFIG_TTL`].
// Unreachable under cfg(test): every send short-circuits into the capture
// sink before the configured target is consulted.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn current_cloud() -> Option<Arc<K2Cloud>> {
    static CACHE: Mutex<Option<(Instant, Option<Arc<K2Cloud>>)>> = Mutex::new(None);
    k2_core::push::set_instance_id(crate::boot_status::instance_id());
    let mut slot = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, cloud)) = slot.as_ref() {
        if at.elapsed() < CONFIG_TTL {
            return cloud.clone();
        }
    }
    let cloud = K2Cloud::from_config().map(Arc::new);
    *slot = Some((Instant::now(), cloud.clone()));
    cloud
}

/// The resolved gateway config for status reporting (§5.6 `push`). `None`
/// under test (no gateway is ever configured there).
pub(crate) fn current_config() -> Option<k2_core::push::GatewayConfig> {
    #[cfg(test)]
    {
        None
    }
    #[cfg(not(test))]
    {
        current_cloud().map(|c| c.config().clone())
    }
}

/// The production air-gap probe: [`k2_core::airgap::enabled`], read on
/// EVERY send because air-gap can flip at runtime (TP5).
pub(crate) fn prod_airgap_on() -> bool {
    k2_core::airgap::enabled()
}

#[cfg(test)]
thread_local! {
    /// Test-only air-gap for THIS thread's sends. Flipping the real
    /// process-wide flag would silence every other test's pushes.
    static TEST_AIRGAP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test-only: turn this thread's air-gap on or off.
#[cfg(test)]
pub(crate) fn set_test_airgap(on: bool) {
    TEST_AIRGAP.with(|c| c.set(on));
}

/// The air-gap check every push passes, all kinds (TP5).
pub(crate) fn airgap_blocks() -> bool {
    #[cfg(test)]
    {
        TEST_AIRGAP.with(|c| c.get())
    }
    #[cfg(not(test))]
    {
        prod_airgap_on()
    }
}

/// Log an air-gap drop once per boot (TP5), not once per push.
pub(crate) fn note_airgap_drop() {
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        k2_core::log_debug!("[push] air-gap is on: no push of any kind leaves this daemon");
    }
}

/// Log a budget drop at most once a minute (§6.3): the push is dropped,
/// never queued (tickets, calls, Home chat, cards, badges).
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn note_budget_drop(class: k2_core::push::budget::BudgetClass) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60)) {
        *last = Some(Instant::now());
        k2_core::log_debug!("[push] local {class:?} budget spent; dropping pushes (not queued)");
    }
}

/// Log a coalescer push held over budget at most once a minute (§6.3):
/// its count is kept and rides the person's next push (Thread and project
/// chat lines).
pub(crate) fn note_budget_held(class: k2_core::push::budget::BudgetClass) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60)) {
        *last = Some(Instant::now());
        k2_core::log_debug!("[push] local {class:?} budget spent; held for the next window");
    }
}

/// The ticket send chokepoint: air-gap → (test: capture) → the `Other`
/// budget → a detached send. Never waits on the gateway. Project chat
/// lines take the same `Other` bucket, but in the Thread coalescer
/// ([`take_other_budget`]).
fn dispatch_push(event: PushEvent) {
    if airgap_blocks() {
        note_airgap_drop();
        return;
    }
    // Test seam: unit tests capture the event instead of touching
    // config or spawning senders (no live network in tests).
    #[cfg(test)]
    {
        test_push_capture::capture(&event);
        crate::badge_push::alert_sent(&event);
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return;
        };
        // Off the route thread: resolving people/devices reads files.
        std::thread::spawn(move || {
            for (principal, devices) in ticket_or_project_targets(&event) {
                // One dispatch per person (TP29), each taking one token
                // from the `Other` bucket (never the Thread one).
                if !budget::global().try_take(budget::BudgetClass::Other, budget::OTHER_PER_HOUR, Instant::now()) {
                    note_budget_drop(budget::BudgetClass::Other);
                    return;
                }
                if airgap_blocks() {
                    note_airgap_drop();
                    return;
                }
                crate::badge_push::alert_sent(&event);
                if let Err(e) = cloud.dispatch_rechecked(&event, &k2_core::read_state::badge_key_for_shared(&principal), &devices) {
                    k2_core::log_debug!("[push] dispatch failed ({}): {e}", cloud.label());
                }
            }
        });
    }
}

/// Ticket/project recipients (§10): the event's targets (assignees, or
/// every device), minus removed/disabled logins and people whose server
/// bell is off, grouped by person.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn ticket_or_project_targets(
    event: &PushEvent,
) -> Vec<(String, Vec<k2_core::push_devices::PushDevice>)> {
    let devices = match event.target_usernames() {
        Some(users) => push_devices::list_devices_for_usernames(users),
        None => push_devices::list_devices(),
    }
    .unwrap_or_default();
    let people = match k2_core::notify_prefs::People::load() {
        Ok(p) => p,
        Err(e) => {
            k2_core::log_debug!("[push] people load failed: {e}");
            return Vec::new();
        }
    };
    let prefs = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if k2_core::notify_prefs::tables_exist(&conn) {
            k2_core::notify_prefs::PrefsSnapshot::load(&conn).unwrap_or_default()
        } else {
            k2_core::notify_prefs::PrefsSnapshot::default()
        }
    };
    group_by_person(&people, k2_core::notify_prefs::bell_allowed_devices(&people, &prefs, devices))
}

/// Group devices by their person key (sorted by person).
pub(crate) fn group_by_person(
    people: &k2_core::notify_prefs::People,
    devices: Vec<k2_core::push_devices::PushDevice>,
) -> Vec<(String, Vec<k2_core::push_devices::PushDevice>)> {
    let mut out: std::collections::BTreeMap<String, Vec<k2_core::push_devices::PushDevice>> =
        Default::default();
    for d in devices {
        if let Some(person) = people.device_person(&d.username) {
            out.entry(person).or_default().push(d);
        }
    }
    out.into_iter().collect()
}

/// Take `calls` gateway calls from the Thread bucket (§6.3), all or
/// nothing: 30/h on the per-daemon relay path, 5/h on the shared token.
/// A dispatch is one call, or two when one person's phones split on
/// previews. Dormant/test: always granted (nothing leaves anyway).
pub(crate) fn take_thread_budget(now: Instant, calls: usize) -> bool {
    #[cfg(test)]
    {
        let _ = (now, calls);
        true
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return true;
        };
        let per_hour = k2_core::push::RelayPath::of(cloud.config(), unix_now()).thread_per_hour();
        budget::global().try_take_n(budget::BudgetClass::Thread, per_hour, now, calls)
    }
}

/// Take `calls` gateway calls from the `Other` bucket (tickets and project
/// chat), all or nothing: [`budget::OTHER_PER_HOUR`]. Project chat lines
/// take it in the Thread coalescer (project-chat-thread-v1 P6), so a busy
/// Thread never holds them back. Dormant/test: always granted (nothing
/// leaves anyway).
pub(crate) fn take_other_budget(now: Instant, calls: usize) -> bool {
    #[cfg(test)]
    {
        let _ = (now, calls);
        true
    }
    #[cfg(not(test))]
    {
        if current_cloud().is_none() {
            return true;
        }
        budget::global().try_take_n(budget::BudgetClass::Other, budget::OTHER_PER_HOUR, now, calls)
    }
}

/// Send one coalesced Thread push (one person's devices) — air-gap is
/// checked again here, then a detached send. Test: the capture sink.
/// `K2Cloud::dispatch` sends a preview only to devices with `previews` on
/// and the generic body to the rest; the coalescer already took one
/// budget call per payload variant from the same device rows (a phone
/// that re-registers in between can at most add one call).
pub(crate) fn deliver_thread(event: PushEvent) {
    if airgap_blocks() {
        note_airgap_drop();
        return;
    }
    // Permission cards (prd-agent-settings-cards-v1 rev 3.1 §6.7): never
    // coalesced, so the budget is taken here, from the card bucket, one
    // push per person an hour-window of 30. Over it, the push is dropped
    // (the card is on the Thread and in "Waiting on you").
    if let PushEvent::ThreadPost(t) = &event {
        if t.budget.is_card()
            && !budget::global().try_take_for(
                budget::BudgetClass::Permission,
                &t.principal,
                budget::PERMISSION_PER_HOUR,
                Instant::now(),
                1,
            )
        {
            note_budget_drop(budget::BudgetClass::Permission);
            return;
        }
        // The Thread coalescer notes its own alerts; a card never passes it.
        if t.budget.is_card() {
            crate::badge_push::alert_sent(&event);
        }
    }
    #[cfg(test)]
    {
        test_push_capture::capture(&event);
    }
    #[cfg(not(test))]
    {
        let Some(cloud) = current_cloud() else {
            return;
        };
        // project-chat-thread-v1 (P6): a project chat line's coalesced push
        // comes this way too; it was dropped here (only ThreadPost was
        // sent), so no phone heard a project line outside test builds.
        let (principal, logins) = match &event {
            PushEvent::ThreadPost(t) => (t.principal.clone(), t.device_usernames.clone()),
            PushEvent::ProjectPost(p) => (p.principal.clone(), p.device_usernames.clone()),
            _ => return,
        };
        std::thread::spawn(move || {
            let devices = push_devices::list_devices_for_usernames(&logins).unwrap_or_default();
            if let Err(e) = cloud.dispatch_rechecked(&event, &k2_core::read_state::badge_key_for_shared(&principal), &devices) {
                k2_core::log_debug!("[push] thread dispatch failed ({}): {e}", cloud.label());
            }
        });
    }
}

#[cfg_attr(test, allow(dead_code))]
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg_attr(not(test), allow(dead_code))]
/// Fire-and-forget core, target injected for testability: `None` =
/// DORMANT no-op (returns `None`); `Some` sends on a detached thread —
/// the route handler never waits on the gateway, and per the
/// `PushTarget` contract a failure is logged, never retried or queued.
fn dispatch_with(
    target: Option<Arc<dyn PushTarget>>,
    event: PushEvent,
) -> Option<std::thread::JoinHandle<()>> {
    let target = target?;
    Some(std::thread::spawn(move || {
        if let Err(e) = target.send(&event) {
            k2_core::log_debug!("[push] dispatch failed ({}): {e}", target.label());
        }
    }))
}

/// Test-only capture sink for [`dispatch_push`]. Process-global and
/// additive (the agent-hooks capture-sink idiom): trigger tests take a
/// [`mark`](test_push_capture::mark), drive a route, then assert on
/// [`since`](test_push_capture::since) filtered by their own unique
/// ids — cross-test traffic is invisible.
#[cfg(test)]
pub(crate) mod test_push_capture {
    use k2_core::push::PushEvent;
    use std::sync::Mutex;

    static CAPTURED: Mutex<Vec<PushEvent>> = Mutex::new(Vec::new());

    pub(crate) fn capture(event: &PushEvent) {
        CAPTURED.lock().expect("push capture lock").push(event.clone());
    }

    pub(crate) fn mark() -> usize {
        CAPTURED.lock().expect("push capture lock").len()
    }

    pub(crate) fn since(mark: usize) -> Vec<PushEvent> {
        CAPTURED.lock().expect("push capture lock")[mark..].to_vec()
    }
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — Companion C4 push routes + dispatch core
// ──────────────────────────────────────────────────────────────────────
//
// Mirrors feedback_routes' test module: `db::shared()` auto-inits the
// PROCESS-GLOBAL in-memory DB shared across the test binary — every
// test uses its own unique device/token ids.

#[cfg(test)]
mod home_chat_phone_tests {
    use k2_core::{connect_device_pairing as pairing, connect_users, push_devices};

    /// 0.46.19: a Home chat push skips a phone whose sign-in was paired from
    /// the owner token without this computer's own check; the person's own
    /// pairing, and a registration with no sign-in tied to it, still get it.
    #[test]
    fn home_chat_pushes_skip_a_phone_paired_without_a_persons_check() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        connect_users::add_user("pushphone", "a-long-password-3").expect("add_user");
        let pair = |by: &str| {
            let code = pairing::mint("pushphone", by).unwrap_or_else(|e| panic!("mint: {e:?}"));
            pairing::redeem(&code.code, &format!("dev-{}", by.replace(':', "-")), "Phone").expect("store").expect("pairs").token
        };
        let unchecked = pair("owner-token");
        let own = pair("user:pushphone");
        for (id, sid) in [
            ("hcp-unchecked", Some(connect_users::session_sid(&unchecked))),
            ("hcp-own", Some(connect_users::session_sid(&own))),
            ("hcp-untied", None),
        ] {
            push_devices::upsert_device_for_session(id, "apns", &format!("tok-{id}"), "pushphone", None, sid.as_deref()).expect("register");
        }
        let all = push_devices::list_devices_for_usernames(&["pushphone".to_string()]).expect("list");
        assert_eq!(all.len(), 3);
        let mut kept: Vec<String> = super::home_chat_phones(all).into_iter().map(|d| d.device_id).collect();
        kept.sort();
        assert_eq!(kept, vec!["hcp-own".to_string(), "hcp-untied".to_string()]);
    }

    /// 0.46.19 update: the owner's own phone paired from the owner token
    /// keeps its Home chat pushes after the first start's review; another
    /// login's gets none until the owner keeps it.
    #[test]
    fn after_the_update_the_owners_phone_keeps_its_pushes() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        connect_users::add_user("pushboss", "a-long-password-3").expect("add_user");
        connect_users::set_role("pushboss", connect_users::Role::Owner).expect("owner");
        connect_users::add_user("pushmate", "a-long-password-3").expect("add_user");
        k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["pushboss"] })).expect("link");
        let pair = |user: &str| {
            let code = pairing::mint(user, "owner-token").unwrap_or_else(|e| panic!("mint: {e:?}"));
            pairing::redeem(&code.code, &format!("dev-{user}"), "Phone").expect("store").expect("pairs").token
        };
        let boss = pair("pushboss");
        let mate = pair("pushmate");
        crate::connect_device_routes::review_at_boot();
        for (id, tok, user) in [("up-boss", &boss, "pushboss"), ("up-mate", &mate, "pushmate")] {
            let sid = connect_users::session_sid(tok);
            push_devices::upsert_device_for_session(id, "apns", &format!("tok-{id}"), user, None, Some(&sid)).expect("register");
        }
        let phones = |users: &[&str]| -> Vec<String> {
            let names: Vec<String> = users.iter().map(|u| u.to_string()).collect();
            let mut v: Vec<String> = super::home_chat_phones(push_devices::list_devices_for_usernames(&names).expect("list"))
                .into_iter()
                .map(|d| d.device_id)
                .collect();
            v.sort();
            v
        };
        assert_eq!(phones(&["pushboss", "pushmate"]), vec!["up-boss".to_string()]);
        let id = connect_users::device_sessions(Some("pushmate")).expect("list")[0].id.clone();
        connect_users::keep_device_session(&id).expect("keep");
        assert_eq!(phones(&["pushboss", "pushmate"]), vec!["up-boss".to_string(), "up-mate".to_string()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn did(label: &str) -> String {
        format!("dev-routes-{label}-{}", uuid::Uuid::new_v4())
    }

    fn tok(label: &str) -> String {
        format!("tok-routes-{label}-{}", uuid::Uuid::new_v4())
    }

    fn post_json(path: &str, body: serde_json::Value, username: &str) -> CliResponse {
        dispatch_post(path, body.to_string().as_bytes(), username)
    }

    fn ok_json(resp: CliResponse) -> serde_json::Value {
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
        assert_eq!(v["ok"], true, "body={v}");
        v
    }

    /// GET on the POST-only mutations answers an explicit 405 —
    /// through the module dispatch AND the full `cli::dispatch` chain
    /// (feedback_post_only_route_guards house rule); unknown push
    /// paths stay unclaimed on GET and 404 on POST.
    #[test]
    fn push_mutations_405_on_get_and_post_404_unknown() {
        let params = HashMap::new();
        for route in ["/cli/push/register-device", "/cli/push/unregister-device", "/cli/push/device/e2e"] {
            let resp = dispatch(route, &params).expect("route claimed");
            assert_eq!(resp.status, "405 Method Not Allowed", "route={route}");
            let resp = crate::cli::dispatch(route, &params);
            assert_eq!(
                resp.status, "405 Method Not Allowed",
                "route={route} through the full GET chain"
            );
        }
        assert!(
            dispatch("/cli/push/list-devices", &params).is_none(),
            "unknown push paths are not claimed on GET"
        );
        let resp = dispatch_post("/cli/push/nope", b"{}", "owner");
        assert_eq!(resp.status, "404 Not Found");
    }

    /// register-device round-trip: insert, then re-register the SAME
    /// deviceId with a rotated token and different actor → ONE row,
    /// updated in place, created_at preserved.
    #[test]
    fn register_device_upserts_and_records_resolved_username() {
        let id = did("upsert");
        let t1 = tok("upsert-1");
        let v = ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": t1 }),
            "owner",
        ));
        assert_eq!(v["deviceId"], id.as_str());
        assert_eq!(v["platform"], "apns");
        assert!(v.get("token").is_none(), "V14: the reply never echoes the vendor token");
        assert_eq!(push_devices::get_device(&id).expect("get").expect("row").token, t1);
        assert!(v["e2e"].is_null(), "no key: e2e null");
        assert_eq!(v["username"], "owner", "attribution = the RESOLVED actor");
        let created = v["createdAt"].as_i64().expect("createdAt");
        assert!(created > 0);

        let t2 = tok("upsert-2");
        let v2 = ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "fcm", "token": t2 }),
            "rosson",
        ));
        assert_eq!(v2["platform"], "fcm");
        assert_eq!(push_devices::get_device(&id).expect("get").expect("row").token, t2, "token rotation lands via the upsert");
        assert_eq!(v2["username"], "rosson");
        assert_eq!(v2["createdAt"].as_i64(), Some(created), "created_at survives");

        let mine: Vec<_> = push_devices::list_devices()
            .expect("list")
            .into_iter()
            .filter(|d| d.device_id == id)
            .collect();
        assert_eq!(mine.len(), 1, "one row per deviceId");
        push_devices::remove_device(&id).expect("cleanup");
    }

    /// 0.46.1 previews contract: a new device defaults to `previews:true`;
    /// `previews:false` stores off; a register WITHOUT the field (an older
    /// phone) keeps the stored value; every reply carries `previews` and
    /// `previewsAllowed`; a non-bool `previews` is a usage error.
    #[test]
    fn register_device_previews_default_on_and_absent_keeps_the_stored_value() {
        let _home = crate::test_support::TempHome::new();
        let id = did("previews");
        let reg = |body: serde_json::Value| ok_json(post_json("/cli/push/register-device", body, "owner"));
        let v = reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("pv-1") }));
        assert_eq!(v["previews"], true, "new device: previews on by default: {v}");
        assert_eq!(v["previewsAllowed"], true, "the owner's switch defaults on: {v}");
        let v = reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("pv-2"), "previews": false }));
        assert_eq!(v["previews"], false);
        let v = reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("pv-3") }));
        assert_eq!(v["previews"], false, "absent keeps the stored off");
        assert!(!push_devices::get_device(&id).expect("get").expect("row").previews);
        let v = reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("pv-4"), "previews": true }));
        assert_eq!(v["previews"], true);

        // The owner's master switch shows up as previewsAllowed:false; the
        // device keeps its own choice.
        k2_core::app_settings::update(serde_json::json!({ "pushMessagePreviews": false })).expect("switch off");
        let v = reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("pv-5") }));
        assert_eq!((v["previews"].clone(), v["previewsAllowed"].clone()), (serde_json::json!(true), serde_json::json!(false)));
        k2_core::app_settings::update(serde_json::json!({ "pushMessagePreviews": true })).expect("switch on");

        let resp = post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("pv-6"), "previews": "no" }),
            "owner",
        );
        assert_eq!(resp.status, "400 Bad Request", "previews must be a bool: {}", resp.body);
        push_devices::remove_device(&id).expect("cleanup");
    }

    /// `GET /cli/push/device?deviceId=` reads the stored choice back: the
    /// device's own person and an Admin see it; another Member gets the
    /// same 404 as an unknown id. POST to it is 405; the caller-less GET
    /// chain refuses it.
    #[test]
    fn device_get_reads_previews_back_for_its_person_only() {
        let _home = crate::test_support::TempHome::new();
        k2_core::connect_users::add_user("pvmo", "password123").expect("mo");
        k2_core::connect_users::add_user("pvgina", "password123").expect("gina");
        k2_core::connect_users::set_role("pvgina", k2_core::connect_users::Role::Admin).expect("admin");
        let id = did("get");
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "fcm", "token": tok("get"), "previews": false }),
            "pvmo",
        ));
        let q = |who: &str| {
            let mut params = HashMap::new();
            params.insert("deviceId".to_string(), id.clone());
            handle_device_get(&params, who)
        };
        let v = ok_json(q("pvmo"));
        assert_eq!((v["deviceId"].as_str(), v["previews"].clone(), v["previewsAllowed"].clone()),
            (Some(id.as_str()), serde_json::json!(false), serde_json::json!(true)));
        assert_eq!(ok_json(q("pvgina"))["previews"], false, "an Admin can read it");
        assert_eq!(ok_json(q("owner"))["previews"], false, "the owner can");
        k2_core::connect_users::add_user("pvzed", "password123").expect("zed");
        let resp = q("pvzed");
        assert_eq!(resp.status, "404 Not Found", "another Member: no oracle: {}", resp.body);
        let unknown = {
            let mut params = HashMap::new();
            params.insert("deviceId".to_string(), did("nope"));
            handle_device_get(&params, "owner")
        };
        assert_eq!(unknown.status, "404 Not Found");
        assert_eq!(resp.body, unknown.body, "same answer as an unknown id");
        assert_eq!(handle_device_get(&HashMap::new(), "owner").status, "400 Bad Request", "deviceId required");
        assert_eq!(dispatch_post(DEVICE_PATH, b"{}", "owner").status, "405 Method Not Allowed");
        let resp = dispatch(DEVICE_PATH, &HashMap::new()).expect("claimed");
        assert_eq!(resp.status, "403 Forbidden", "no caller on the plain GET chain");
        push_devices::remove_device(&id).expect("cleanup");
    }

    #[test]
    fn register_device_validation_is_loud() {
        for (body, why) in [
            (serde_json::json!({ "platform": "apns", "token": "t" }), "missing deviceId"),
            (serde_json::json!({ "deviceId": "d", "platform": "apns" }), "missing token"),
            (
                serde_json::json!({ "deviceId": "d", "platform": "webpush", "token": "t" }),
                "bad platform",
            ),
        ] {
            let resp = post_json("/cli/push/register-device", body, "owner");
            assert_eq!(resp.status, "400 Bad Request", "{why}: body={}", resp.body);
            let v: serde_json::Value = serde_json::from_str(&resp.body).expect("valid JSON");
            assert_eq!(v["error"]["code"], "usage", "{why}");
        }
        // Malformed JSON is a usage error too, never a 500.
        let resp = dispatch_post("/cli/push/register-device", b"{nope", "owner");
        assert_eq!(resp.status, "400 Bad Request");
    }

    /// A fresh 64-hex PushKit-shaped token.
    fn voip_hex() -> String {
        format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
    }

    /// 0.46.17 (K2 Companion's CallKit ring): `voipToken` is stored per
    /// device; every register states it again (absent, `null` or `""`
    /// clears it, so an older build or the flag off never keeps one); the
    /// reply and the owner's device list say `voip: true|false` and never
    /// the token; a VoIP token on an `fcm` device, one that is not exactly
    /// 64-200 hex characters (spaces and slashes included) or a non-string
    /// one is a usage error that changes nothing.
    #[test]
    fn register_device_voip_token_is_stored_restated_and_never_echoed() {
        let _home = crate::test_support::TempHome::new();
        let id = did("voip");
        let alert = tok("voip");
        let reg = |body: serde_json::Value| post_json("/cli/push/register-device", body, "owner");
        // An old client (no field): works as before, no VoIP token.
        let v = ok_json(reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": alert })));
        assert_eq!(v["voip"], false, "{v}");
        assert_eq!(push_devices::get_device(&id).expect("get").expect("row").voip_token, None);

        let vt = voip_hex();
        let resp = reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": alert, "voipToken": vt }));
        assert!(!resp.body.contains(&vt), "the reply never echoes the VoIP token: {}", resp.body);
        assert!(!resp.body.contains(&alert), "nor the alert token: {}", resp.body);
        let v = ok_json(resp);
        assert_eq!(v["voip"], true, "{v}");
        assert!(v.get("voipToken").is_none() && v.get("voip_token").is_none(), "{v}");
        let row = push_devices::get_device(&id).expect("get").expect("row");
        assert_eq!(row.voip_token.as_deref(), Some(vt.as_str()));
        assert_eq!(row.token, alert, "the alert token is unchanged beside it");

        // The owner's device list: a flag, never the token.
        let list = handle_owner_get(DEVICES_PATH, true);
        assert!(!list.body.contains(&vt), "{}", list.body);
        let lv = ok_json(list);
        let mine = lv["devices"].as_array().expect("devices").iter().find(|d| d["deviceId"] == id.as_str()).expect("listed").clone();
        assert_eq!(mine["voip"], true, "{mine}");

        // Refused: an fcm device, non-hex, outside the relay's 64-200, a
        // trailing or leading space, only spaces, a slash, a non-string.
        // Nothing changes.
        let apns = |t: serde_json::Value| serde_json::json!({ "deviceId": id, "platform": "apns", "token": alert, "voipToken": t });
        for (body, why) in [
            (serde_json::json!({ "deviceId": id, "platform": "fcm", "token": alert, "voipToken": voip_hex() }), "fcm"),
            (apns(serde_json::json!("zz".repeat(32))), "non-hex"),
            (apns(serde_json::json!("abc123")), "too short"),
            (apns(serde_json::json!("a".repeat(63))), "63 characters"),
            (apns(serde_json::json!("a".repeat(201))), "201 characters"),
            (apns(serde_json::json!(format!("{} ", voip_hex()))), "a trailing space"),
            (apns(serde_json::json!(format!(" {}", voip_hex()))), "a leading space"),
            (apns(serde_json::json!("   ")), "only spaces"),
            (apns(serde_json::json!(format!("{}/{}", "a".repeat(32), "a".repeat(32)))), "a slash"),
            (apns(serde_json::json!(42)), "not a string"),
        ] {
            let resp = reg(body);
            assert_eq!(resp.status, "400 Bad Request", "{why}: {}", resp.body);
            let e: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
            assert_eq!(e["error"]["code"], "usage", "{why}");
            let row = push_devices::get_device(&id).expect("get").expect("row");
            assert_eq!(row.voip_token.as_deref(), Some(vt.as_str()), "{why}: unchanged");
            assert_eq!(row.platform, "apns", "{why}: unchanged");
        }

        // Accepted: exactly 64 and exactly 200 hex characters, either case,
        // stored as sent.
        for (t, why) in [
            ("A".repeat(32) + &"f".repeat(32), "64 characters, mixed case"),
            ("0".repeat(100) + &"aBcDeF0123".repeat(10), "200 characters"),
        ] {
            let v = ok_json(reg(apns(serde_json::json!(t))));
            assert_eq!(v["voip"], true, "{why}: {v}");
            assert_eq!(push_devices::get_device(&id).expect("get").expect("row").voip_token.as_deref(), Some(t.as_str()), "{why}");
        }

        // Every register restates it: absent, null and "" each clear it.
        for clear in [None, Some(serde_json::Value::Null), Some(serde_json::json!(""))] {
            ok_json(reg(serde_json::json!({ "deviceId": id, "platform": "apns", "token": alert, "voipToken": voip_hex() })));
            let mut body = serde_json::json!({ "deviceId": id, "platform": "apns", "token": alert });
            if let Some(c) = &clear {
                body["voipToken"] = c.clone();
            }
            let v = ok_json(reg(body));
            assert_eq!(v["voip"], false, "{clear:?} clears it: {v}");
            assert_eq!(push_devices::get_device(&id).expect("get").expect("row").voip_token, None, "{clear:?}");
        }
        push_devices::remove_device(&id).expect("cleanup");
    }

    #[test]
    fn unregister_device_removes_and_tolerates_misses() {
        let id = did("unreg");
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "fcm", "token": tok("unreg") }),
            "owner",
        ));
        let v = ok_json(post_json(
            "/cli/push/unregister-device",
            serde_json::json!({ "deviceId": id }),
            "owner",
        ));
        assert_eq!(v["removed"], true);
        let v = ok_json(post_json(
            "/cli/push/unregister-device",
            serde_json::json!({ "deviceId": id }),
            "owner",
        ));
        assert_eq!(v["removed"], false, "already-gone unregister is a fine no-op");
        assert!(
            !push_devices::list_devices().expect("list").iter().any(|d| d.device_id == id),
            "device gone"
        );

        let resp = post_json("/cli/push/unregister-device", serde_json::json!({}), "owner");
        assert_eq!(resp.status, "400 Bad Request", "missing deviceId is loud");
    }

    /// Recording PushTarget for the dispatch core.
    struct Recorder(Arc<Mutex<Vec<PushEvent>>>);

    impl PushTarget for Recorder {
        fn send(&self, event: &PushEvent) -> Result<(), k2_core::push::PushError> {
            self.0.lock().expect("recorder lock").push(event.clone());
            Ok(())
        }

        fn label(&self) -> String {
            "Recorder".to_string()
        }
    }

    /// The dormancy contract: no configured target → `dispatch_with`
    /// is a pure no-op (no thread, no send); a configured target gets
    /// the event on a detached thread.
    #[test]
    fn dispatch_with_is_dormant_without_a_target_and_sends_with_one() {
        assert!(
            dispatch_with(
                None,
                PushEvent::FeedbackCreated {
                    agent_name: "a".into(),
                    feedback_id: "f".into(),
                    assignees: vec![],
                },
            )
            .is_none(),
            "unconfigured push must be a silent no-op (DORMANT)"
        );

        let seen = Arc::new(Mutex::new(Vec::new()));
        let handle = dispatch_with(
            Some(Arc::new(Recorder(seen.clone()))),
            PushEvent::ProjectMessageCreated {
                project_name: "Apollo".into(),
                group_id: "pg-1".into(),
            },
        )
        .expect("configured target spawns a send");
        handle.join().expect("sender thread");
        let events = seen.lock().expect("recorder lock");
        assert_eq!(events.len(), 1);
        match &events[0] {
            PushEvent::ProjectMessageCreated { project_name, group_id } => {
                assert_eq!(project_name, "Apollo");
                assert_eq!(group_id, "pg-1");
            }
            other => panic!("wrong event dispatched: {other:?}"),
        }
    }

    /// A project line for the notify helper (project-chat-thread-v1: the
    /// push is built from the stored line).
    fn line(group_id: &str, seq: i64, body: &str) -> k2_core::project_groups::ProjectGroupMessage {
        k2_core::project_groups::ProjectGroupMessage {
            id: uuid::Uuid::new_v4().to_string(),
            group_id: group_id.to_string(),
            author: "cortana".into(),
            body: body.into(),
            created_at: 1,
            seq,
            author_kind: "agent".into(),
            client_msg_id: None,
            attachments: Vec::new(),
            deleted: false,
        }
    }

    /// The notify helpers shape content-free events (IDs + names
    /// only) — asserted through the same capture sink the route
    /// trigger tests use. (A project line with no text pushes no text.)
    #[test]
    fn notify_helpers_shape_content_free_events() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        push_devices::upsert_device(&did("notify"), "apns", &tok("notify"), "owner").expect("owner phone");
        let fid = format!("fb-notify-{}", uuid::Uuid::new_v4());
        let gid = k2_core::project_groups::create_group(&format!("notify-{}", uuid::Uuid::new_v4())).expect("group").id;
        let mark = test_push_capture::mark();
        notify_feedback_created("cortana", &fid, &[]);
        notify_project_message_created("Apollo", &gid, &line(&gid, 12, ""), None);
        let events = test_push_capture::since(mark);
        let mine: Vec<_> = events
            .iter()
            .filter(|e| match e {
                PushEvent::FeedbackCreated { feedback_id, .. } => feedback_id == &fid,
                PushEvent::ProjectPost(p) => p.group_id == gid,
                _ => false,
            })
            .collect();
        assert_eq!(mine.len(), 2, "both notifies captured: {events:?}");
        assert_eq!(mine[0].title(), "K2");
        assert_eq!(mine[0].body(), "cortana needs you on a ticket");
        assert_eq!(
            mine[0].data(),
            serde_json::json!({ "kind": "ticket", "feedbackId": fid })
        );
        assert_eq!(mine[1].body(), "New message in Apollo");
        assert_eq!(
            mine[1].data(),
            serde_json::json!({ "kind": "project", "groupId": gid, "seq": "12", "unreadTotal": "0", "waitingTotal": "0" }),
            "content-free: ids, the post's seq and the person's totals only"
        );
    }

    /// push-read-hints-v1: a project alert updates `last_told` and the read
    /// filter, for each person it went to. Without this, told 5, alert 6, read
    /// back to 5 is skipped and the phone's badge stays at 6.
    #[test]
    fn a_project_alert_is_noted_as_sent_for_each_person() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        k2_core::connect_users::add_user("prjnote", "password123").expect("user");
        for (id, user) in [("pn1", "owner"), ("pn2", "prjnote")] {
            push_devices::upsert_device(id, "apns", &format!("tok-{id}"), user).expect("device");
        }
        let gid = k2_core::project_groups::create_group(&format!("alertnote-{}", uuid::Uuid::new_v4())).expect("group").id;
        let m = k2_core::project_groups::post_message_as(&gid, "cortana", "agent", "hi").expect("post");
        notify_project_message_created("Apollo", &gid, &m, None);
        let mut notes = crate::badge_push::test_read_capture::alerts_for(&gid);
        notes.sort_by(|a, b| a.0.cmp(&b.0));
        let want = |person: &str, total: i64| {
            (person.to_string(), k2_core::push::ReadKind::Project, gid.clone(), m.seq, Some(k2_core::read_state::Totals { total, waiting_total: 0 }))
        };
        assert_eq!(notes, vec![want("owner", 1), want("prjnote", 1)]);
        // A ticket push carries no totals to note.
        notify_feedback_created("cortana", &format!("fb-note-{gid}"), &[]);
        assert_eq!(crate::badge_push::test_read_capture::alerts_for(&format!("fb-note-{gid}")), Vec::new());
    }

    /// thread-read-v1: a project chat push is per person; the author's own
    /// person never gets it (a Connect user's own post used to buzz their
    /// own phone), a person who muted the chat never gets it, and each
    /// push carries that person's totals.
    #[test]
    fn project_pushes_skip_the_author_and_muted_people_and_carry_totals() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        k2_core::connect_users::add_user("prjalice", "password123").expect("alice");
        k2_core::connect_users::add_user("prjbob", "password123").expect("bob");
        for (id, user) in [("pa1", "owner"), ("pa2", "prjalice"), ("pa3", "prjbob")] {
            push_devices::upsert_device(id, "apns", &format!("tok-{id}"), user).expect("device");
        }
        let gid = k2_core::project_groups::create_group(&format!("selfpush-{}", uuid::Uuid::new_v4())).expect("group").id;
        let m = k2_core::project_groups::post_message_as(&gid, "prjalice", "person", "hi team").expect("post");
        let principals = |events: &[PushEvent]| -> Vec<(String, String)> {
            let mut v: Vec<(String, String)> = events
                .iter()
                .filter_map(|e| match e {
                    PushEvent::ProjectPost(p) if p.group_id == gid => Some((p.principal.clone(), p.unread_total.clone())),
                    _ => None,
                })
                .collect();
            v.sort();
            v
        };
        let mark = test_push_capture::mark();
        notify_project_message_created("Apollo", &gid, &m, Some("prjalice"));
        assert_eq!(
            principals(&test_push_capture::since(mark)),
            vec![("owner".to_string(), "1".to_string()), ("prjbob".to_string(), "1".to_string())],
            "alice never gets her own post; the others have it unread (the chat is newer than them)"
        );
        assert_eq!(m.seq, 1);
        // project-chat-thread-v1: lines coalesce per (project, person), so
        // the mute is shown on a second project's first line.
        let gid2 = k2_core::project_groups::create_group(&format!("selfpush2-{}", uuid::Uuid::new_v4())).expect("group 2").id;
        let m2 = k2_core::project_groups::post_message_as(&gid2, "cortana", "agent", "status").expect("post 2");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::read_state::set_mute(&conn, "owner", k2_core::read_state::KIND_PROJECT, &gid2, true, None).expect("mute");
        }
        let principals2 = |events: &[PushEvent]| -> Vec<(String, String)> {
            let mut v: Vec<(String, String)> = events
                .iter()
                .filter_map(|e| match e {
                    PushEvent::ProjectPost(p) if p.group_id == gid2 => Some((p.principal.clone(), p.unread_total.clone())),
                    _ => None,
                })
                .collect();
            v.sort();
            v
        };
        let mark = test_push_capture::mark();
        notify_project_message_created("Apollo", &gid2, &m2, None);
        assert_eq!(
            principals2(&test_push_capture::since(mark)),
            vec![("prjalice".to_string(), "1".to_string()), ("prjbob".to_string(), "2".to_string())],
            "a muted chat never pushes; an agent's line goes to every other person"
        );
    }

    /// TP12: a Member cannot unregister someone else's phone (and learns
    /// nothing: the answer is the same as a miss); the owner of the device
    /// and an Admin can.
    #[test]
    fn unregister_is_limited_to_the_devices_person_or_an_admin() {
        let _home = crate::test_support::TempHome::new();
        k2_core::connect_users::add_user("tp12mo", "password123").expect("mo");
        k2_core::connect_users::add_user("tp12gina", "password123").expect("gina");
        k2_core::connect_users::set_role("tp12gina", k2_core::connect_users::Role::Admin).expect("admin");
        let id = did("tp12");
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("tp12") }),
            "owner",
        ));
        let v = ok_json(post_json("/cli/push/unregister-device", serde_json::json!({ "deviceId": id }), "tp12mo"));
        assert_eq!(v["removed"], false, "a Member can't remove the owner's phone");
        assert!(push_devices::list_devices().expect("list").iter().any(|d| d.device_id == id), "still there");
        let v = ok_json(post_json("/cli/push/unregister-device", serde_json::json!({ "deviceId": id }), "tp12gina"));
        assert_eq!(v["removed"], true, "an Admin can");
        // The device's own login can.
        let id2 = did("tp12-own");
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id2, "platform": "fcm", "token": tok("tp12-own") }),
            "tp12mo",
        ));
        let v = ok_json(post_json("/cli/push/unregister-device", serde_json::json!({ "deviceId": id2 }), "tp12mo"));
        assert_eq!(v["removed"], true);
    }

    /// TP11: removing a login drops its phones and its notification rows.
    #[test]
    fn removing_a_user_drops_their_devices() {
        let _home = crate::test_support::TempHome::new();
        k2_core::connect_users::add_user("tp11gone", "password123").expect("add");
        let id = did("tp11");
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok("tp11") }),
            "tp11gone",
        ));
        k2_core::connect_users::remove_user("tp11gone").expect("remove");
        assert!(
            !push_devices::list_devices().expect("list").iter().any(|d| d.device_id == id),
            "a removed login's phone must not keep getting pushes"
        );
    }

    /// 0.46.3: register-device from a Connect login links the phone to
    /// that login (`sessionLinked: true`); `POST /cli/auth/logout` of that
    /// login drops it, while the same person's other login keeps its phone
    /// and the owner's phone (`sessionLinked: false`) is untouched.
    #[test]
    fn push_logout_ends_only_that_logins_registration() {
        let _home = crate::test_support::TempHome::new();
        k2_core::connect_users::add_user("pushlogout", "password123").expect("add");
        let a = k2_core::connect_users::create_session("pushlogout");
        let b = k2_core::connect_users::create_session("pushlogout");
        let (ida, idb, ido) = (did("lo-a"), did("lo-b"), did("lo-owner"));
        let reg = |id: &str, user: &str, sid: Option<String>| {
            ok_json(dispatch_post_for_session(
                "/cli/push/register-device",
                serde_json::json!({ "deviceId": id, "platform": "apns", "token": tok(id) }).to_string().as_bytes(),
                user,
                sid.as_deref(),
            ))
        };
        let v = reg(&ida, "pushlogout", Some(k2_core::connect_users::session_sid(&a)));
        assert_eq!(v["sessionLinked"], true, "a login's registration is linked: {v}");
        assert!(v.get("sessionSid").is_none() && !v.to_string().contains(&a), "never echoes the token or sid: {v}");
        reg(&idb, "pushlogout", Some(k2_core::connect_users::session_sid(&b)));
        let v = reg(&ido, "owner", None);
        assert_eq!(v["sessionLinked"], false, "the owner token has no login: {v}");

        let (resp, user) = crate::connect_users_routes::handle_logout_with_user(&a);
        assert_eq!(resp.status, "200 OK");
        assert_eq!(user.as_deref(), Some("pushlogout"));
        let ids: Vec<String> = push_devices::list_devices().expect("list").into_iter().map(|d| d.device_id).collect();
        assert!(!ids.contains(&ida), "the logged-out phone stops getting pushes");
        assert!(ids.contains(&idb), "the same person's other login keeps its phone");
        assert!(ids.contains(&ido), "the owner's phone is untouched");
        remove_device(&idb);
        remove_device(&ido);
    }

    fn remove_device(id: &str) {
        push_devices::remove_device(id).expect("cleanup");
    }

    /// TP5: air-gap is checked on EVERY send, for every kind — flipped
    /// between two sends, the second is dropped, and turning it off lets
    /// the next one through again.
    #[test]
    fn airgap_is_checked_on_every_send() {
        let fid = format!("fb-airgap-{}", uuid::Uuid::new_v4());
        let ours = |events: Vec<PushEvent>| {
            events
                .into_iter()
                .filter(|e| matches!(e, PushEvent::FeedbackCommented { feedback_id, .. } if feedback_id == &fid))
                .count()
        };
        let mark = test_push_capture::mark();
        notify_feedback_commented(&fid, &[]);
        assert_eq!(ours(test_push_capture::since(mark)), 1, "air-gap off: sent");

        set_test_airgap(true);
        let mark = test_push_capture::mark();
        notify_feedback_commented(&fid, &[]);
        notify_project_message_created("Apollo", &fid, &line(&fid, 1, "x"), None);
        set_test_airgap(false);
        let after: Vec<_> = test_push_capture::since(mark)
            .into_iter()
            .filter(|e| match e {
                PushEvent::FeedbackCommented { feedback_id, .. } => feedback_id == &fid,
                PushEvent::ProjectMessageCreated { group_id, .. } => group_id == &fid,
                PushEvent::ProjectPost(p) => p.group_id == fid,
                _ => false,
            })
            .collect();
        assert!(after.is_empty(), "air-gap on: zero sends of any kind, got {after:?}");

        let mark = test_push_capture::mark();
        notify_feedback_commented(&fid, &[]);
        assert_eq!(ours(test_push_capture::since(mark)), 1, "air-gap off again: sent");
    }

    /// The production probe is the real air-gap flag, read live: the
    /// runtime setting mirror (`airgap::set_setting_enabled`) and the env
    /// both flip it without a restart.
    #[test]
    fn prod_airgap_probe_reads_the_live_flag() {
        let _env = k2_core::test_env::EnvVar::remove("K2_AIRGAP");
        let _home = crate::test_support::TempHome::new();
        k2_core::airgap::set_setting_enabled(false);
        assert!(!prod_airgap_on() || k2_core::airgap::baked());
        k2_core::airgap::set_setting_enabled(true);
        assert!(prod_airgap_on(), "runtime setting flip is seen on the next send");
        k2_core::airgap::set_setting_enabled(false);
        let _on = k2_core::test_env::EnvVar::set("K2_AIRGAP", "1");
        assert!(prod_airgap_on(), "env flip is seen too");
    }

    /// §10 / Q5: the server bell silences ticket and project pushes too;
    /// disabled logins get none; each person is its own dispatch (TP29).
    #[test]
    fn ticket_and_project_targets_follow_the_bell_per_person() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        for (u, role) in [("bellmo", None), ("bellgina", None), ("belldis", None), ("bellz", Some(k2_core::connect_users::Role::Admin))] {
            k2_core::connect_users::add_user(u, "password123").expect("user");
            if let Some(r) = role {
                k2_core::connect_users::set_role(u, r).expect("role");
            }
        }
        k2_core::connect_users::set_disabled("belldis", true).expect("disable");
        k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["bellz"] })).expect("link");
        for (id, user) in [("b1", "owner"), ("b2", "bellz"), ("b3", "bellmo"), ("b4", "bellgina"), ("b5", "belldis")] {
            push_devices::upsert_device(id, "apns", &format!("tok-{id}"), user).expect("device");
        }
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::notify_prefs::set_server(&conn, "bellgina", false, "bellgina").expect("bell off");
        }
        let groups = ticket_or_project_targets(&PushEvent::ProjectMessageCreated {
            project_name: "Apollo".into(),
            group_id: "g".into(),
        });
        let shape: Vec<(String, Vec<String>)> = groups
            .into_iter()
            .map(|(p, d)| (p, d.into_iter().map(|x| x.username).collect()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("bellmo".to_string(), vec!["bellmo".to_string()]),
                ("owner".to_string(), vec!["owner".to_string(), "bellz".to_string()]),
            ],
            "bell-off gina and disabled dis are skipped; the linked login is the owner"
        );
        // Assignee targeting still narrows, and still follows the bell.
        let groups = ticket_or_project_targets(&PushEvent::FeedbackCommented {
            feedback_id: "f".into(),
            assignees: vec!["bellgina".into(), "bellmo".into()],
        });
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, "bellmo");
    }

    // ── prd-e2e-push-v1: registration, replies, owner routes ─────────────

    fn e2e_json(seed: u8) -> (serde_json::Value, String) {
        use base64::Engine as _;
        let (_, pk) = k2_core::push::seal::derive_keypair(&[seed; 32]);
        let psk = vec![seed ^ 0x33; 32];
        let b64 = k2_core::push::seal::B64;
        (
            serde_json::json!({
                "v": 1,
                "suite": "p256-sha256-aes256gcm-psk",
                "publicKey": b64.encode(&pk),
                "psk": b64.encode(&psk),
                "createdAt": 1_760_960_000,
            }),
            k2_core::push::seal::key_id(&pk),
        )
    }

    fn register_ctx(body: serde_json::Value, username: &str, ctx: &PushCallCtx) -> CliResponse {
        dispatch_post_ctx("/cli/push/register-device", body.to_string().as_bytes(), username, ctx)
    }

    /// §7.1: `e2e` stores the key (the reply carries `keyId`, never the
    /// key, PSK or vendor token); absent keeps it; `null` deletes it; a bad
    /// key is a usage error naming the field.
    #[test]
    fn register_e2e_absent_keeps_null_deletes_and_the_reply_never_echoes_secrets() {
        let id = did("e2e-reg");
        let t = tok("e2e-reg");
        let (e2e, kid) = e2e_json(7);
        let v = ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": t, "e2e": e2e }),
            "owner",
        ));
        assert_eq!(v["e2e"]["keyId"], kid.as_str());
        assert_eq!(v["e2e"]["suite"], "p256-sha256-aes256gcm-psk");
        assert_eq!(v["e2e"]["alertBytes"], 1536);
        assert_eq!(v["e2e"]["nudgeBytes"], 256);
        assert_eq!(v["e2e"]["active"], false, "no relay under test: not active yet");
        let exp = v["e2e"]["expiresAt"].as_i64().expect("expiresAt");
        assert_eq!(v["e2e"]["rotateAfter"].as_i64().expect("rotate") + 30 * 86_400, exp);
        let wire = v.to_string();
        assert!(v.get("token").is_none() && !wire.contains(&t), "no vendor token: {wire}");
        assert!(!wire.contains(e2e["publicKey"].as_str().expect("pk")), "no public key echoed");
        assert!(!wire.contains(e2e["psk"].as_str().expect("psk")), "no PSK echoed");
        // Absent keeps it.
        let v = ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": t }),
            "owner",
        ));
        assert_eq!(v["e2e"]["keyId"], kid.as_str(), "absent e2e keeps the key");
        // GET /cli/push/device carries it too.
        let mut params = HashMap::new();
        params.insert("deviceId".to_string(), id.clone());
        let g = ok_json(handle_device_get(&params, "owner"));
        assert_eq!(g["e2e"]["keyId"], kid.as_str());
        assert!(g.get("token").is_none());
        // null deletes it.
        let v = ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": t, "e2e": null }),
            "owner",
        ));
        assert!(v["e2e"].is_null(), "null deletes the key");
        assert!(k2_core::push_device_keys::get_key(&id).expect("get").is_none());
        // Bad keys: usage errors naming the field; nothing stored.
        for (field, bad) in [
            ("e2e.suite", serde_json::json!({ "v": 1, "suite": "x", "publicKey": e2e["publicKey"], "psk": e2e["psk"] })),
            ("e2e.v", serde_json::json!({ "v": 9, "suite": "p256-sha256-aes256gcm-psk", "publicKey": e2e["publicKey"], "psk": e2e["psk"] })),
            ("e2e.psk", serde_json::json!({ "v": 1, "suite": "p256-sha256-aes256gcm-psk", "publicKey": e2e["publicKey"], "psk": "AAAA" })),
            ("e2e.publicKey", serde_json::json!({ "v": 1, "suite": "p256-sha256-aes256gcm-psk", "publicKey": "AAAA", "psk": e2e["psk"] })),
        ] {
            let r = post_json(
                "/cli/push/register-device",
                serde_json::json!({ "deviceId": id, "platform": "apns", "token": t, "e2e": bad }),
                "owner",
            );
            assert_eq!(r.status, "400 Bad Request", "{field}: {}", r.body);
            assert!(r.body.contains(field), "{field}: {}", r.body);
            assert!(r.body.contains("\"usage\""), "{}", r.body);
        }
        assert!(k2_core::push_device_keys::get_key(&id).expect("get").is_none());
        push_devices::remove_device(&id).expect("cleanup");
    }

    /// V15 belt: a key through the hosted web path is refused, and nothing
    /// is stored. A key-less register through it still works (today).
    #[test]
    fn register_e2e_through_the_web_path_is_refused() {
        let id = did("e2e-web");
        let t = tok("e2e-web");
        let (e2e, _) = e2e_json(8);
        let web = PushCallCtx { session_sid: None, owner: true, via_web: true };
        let r = register_ctx(serde_json::json!({ "deviceId": id, "platform": "apns", "token": t, "e2e": e2e }), "owner", &web);
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("e2e_needs_direct_path"), "{}", r.body);
        assert!(push_devices::get_device(&id).expect("get").is_none(), "nothing stored");
        ok_json(register_ctx(serde_json::json!({ "deviceId": id, "platform": "apns", "token": t }), "owner", &web));
        push_devices::remove_device(&id).expect("cleanup");
    }

    /// V12 through the route: another login re-registering the same device
    /// id drops the first person's key.
    #[test]
    fn a_new_login_registering_the_device_drops_the_old_key() {
        let id = did("e2e-owner");
        let t = tok("e2e-owner");
        let (e2e, _) = e2e_json(9);
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": t, "e2e": e2e }),
            "gina",
        ));
        assert!(k2_core::push_device_keys::get_key(&id).expect("get").is_some());
        let v = ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "apns", "token": t }),
            "mo",
        ));
        assert!(v["e2e"].is_null(), "gina's key must not stay on mo's row");
        assert!(k2_core::push_device_keys::get_key(&id).expect("get").is_none());
        push_devices::remove_device(&id).expect("cleanup");
    }

    /// §4a: the switch and the override are owner-only; GET on the POST
    /// override is 405; values are validated loudly.
    #[test]
    fn e2e_switch_and_override_are_owner_only_and_validated() {
        crate::test_support::with_temp_home(|| {
            let member = PushCallCtx { session_sid: Some("cu_x"), owner: false, via_web: false };
            let owner = PushCallCtx { session_sid: None, owner: true, via_web: false };
            let post = |path: &str, body: serde_json::Value, ctx: &PushCallCtx| {
                dispatch_post_ctx(path, body.to_string().as_bytes(), "someone", ctx)
            };
            // Not the owner: 403 for every owner route, nothing changes.
            let r = post(E2E_PATH, serde_json::json!({ "mode": "off" }), &member);
            assert_eq!(r.status, "403 Forbidden");
            assert!(r.body.contains("owner_only"));
            assert_eq!(handle_owner_get(DEVICES_PATH, false).status, "403 Forbidden");
            assert_eq!(handle_owner_get(E2E_PATH, false).status, "403 Forbidden");
            let r = post(DEVICE_E2E_PATH, serde_json::json!({ "deviceId": "x", "mode": "off" }), &member);
            assert_eq!(r.status, "403 Forbidden");
            assert_eq!(k2_core::app_settings::load().push_e2e, "sealed-when-supported", "default");
            // The owner: set and read back; a bad mode is a usage error.
            ok_json(post(E2E_PATH, serde_json::json!({ "mode": "off" }), &owner));
            assert_eq!(k2_core::app_settings::load().push_e2e, "off");
            let g = ok_json(handle_owner_get(E2E_PATH, true));
            assert_eq!(g["mode"], "off");
            let r = post(E2E_PATH, serde_json::json!({ "mode": "sealed" }), &owner);
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);
            assert_eq!(k2_core::app_settings::load().push_e2e, "off", "a bad mode writes nothing");
            ok_json(post(E2E_PATH, serde_json::json!({ "mode": "sealed-only" }), &owner));
            ok_json(post(E2E_PATH, serde_json::json!({ "mode": "sealed-when-supported" }), &owner));
            // The override.
            let id = did("e2e-ov");
            let (e2e, kid) = e2e_json(10);
            ok_json(post_json(
                "/cli/push/register-device",
                serde_json::json!({ "deviceId": id, "platform": "fcm", "token": tok("ov"), "e2e": e2e }),
                "owner",
            ));
            let v = ok_json(post(DEVICE_E2E_PATH, serde_json::json!({ "deviceId": id, "mode": "off" }), &owner));
            assert_eq!(v["override"], "off");
            let list = ok_json(handle_owner_get(DEVICES_PATH, true));
            let row = list["devices"].as_array().expect("devices").iter().find(|d| d["deviceId"] == id.as_str()).expect("row").clone();
            assert_eq!(row["status"], "Not encrypted (override)");
            assert_eq!(row["e2e"]["keyId"], kid.as_str());
            assert_eq!(row["e2e"]["override"], "off");
            assert!(row.get("token").is_none() && !list.to_string().contains("\"token\""), "never a token");
            let v = ok_json(post(DEVICE_E2E_PATH, serde_json::json!({ "deviceId": id, "mode": "default" }), &owner));
            assert!(v["override"].is_null());
            let r = post(DEVICE_E2E_PATH, serde_json::json!({ "deviceId": id, "mode": "maybe" }), &owner);
            assert_eq!(r.status, "400 Bad Request");
            let r = post(DEVICE_E2E_PATH, serde_json::json!({ "deviceId": "nope", "mode": "off" }), &owner);
            assert_eq!(r.status, "404 Not Found");
            // sealed-only: enforce shows on the phone's reply.
            ok_json(post(E2E_PATH, serde_json::json!({ "mode": "sealed-only" }), &owner));
            let mut params = HashMap::new();
            params.insert("deviceId".to_string(), id.clone());
            let g = ok_json(handle_device_get(&params, "owner"));
            assert_eq!(g["e2e"]["enforce"], true);
            assert_eq!(g["e2e"]["mode"], "sealed-only");
            ok_json(post(DEVICE_E2E_PATH, serde_json::json!({ "deviceId": id, "mode": "off" }), &owner));
            let g = ok_json(handle_device_get(&params, "owner"));
            assert_eq!(g["e2e"]["enforce"], false, "an off override never enforces");
            // An unkeyed phone reads "Update app".
            let old = did("e2e-old");
            ok_json(post_json(
                "/cli/push/register-device",
                serde_json::json!({ "deviceId": old, "platform": "apns", "token": tok("old") }),
                "owner",
            ));
            let list = ok_json(handle_owner_get(DEVICES_PATH, true));
            let row = list["devices"].as_array().expect("devices").iter().find(|d| d["deviceId"] == old.as_str()).expect("row").clone();
            assert_eq!(row["status"], "Update app");
            assert!(row["e2e"].is_null());
            push_devices::remove_device(&id).expect("cleanup");
            push_devices::remove_device(&old).expect("cleanup");
        });
    }

    /// The GET chain refuses the owner reads without a caller (403) and the
    /// override on GET (405).
    #[test]
    fn e2e_routes_on_the_get_chain() {
        let params = HashMap::new();
        assert_eq!(dispatch(DEVICES_PATH, &params).expect("claimed").status, "403 Forbidden");
        assert_eq!(dispatch(E2E_PATH, &params).expect("claimed").status, "403 Forbidden");
        assert_eq!(dispatch(DEVICE_E2E_PATH, &params).expect("claimed").status, "405 Method Not Allowed");
        assert_eq!(dispatch_post(DEVICES_PATH, b"{}", "owner").status, "405 Method Not Allowed");
    }

    /// K4 (0.46.7): `POST /cli/push/device/remove` is the owner's or an
    /// Admin's, POST-only (405 on the GET chain, classified POST/Admin with
    /// no GET row), refuses a Member without touching the row, removes the
    /// row and its key for the owner, and 404s an unknown id.
    #[test]
    fn device_remove_is_post_only_admin_only_and_loud() {
        let params = HashMap::new();
        assert_eq!(dispatch(DEVICE_REMOVE_PATH, &params).expect("claimed").status, "405 Method Not Allowed");
        let row = crate::routes::route_policy::lookup(DEVICE_REMOVE_PATH).expect("classified");
        assert_eq!(row.post, Some(crate::routes::route_policy::Floor::Admin));
        assert_eq!(row.get, None);
        assert!(crate::routes::route_policy::post_allowed(DEVICE_REMOVE_PATH));

        let id = did("k4-remove");
        push_devices::upsert_device(&id, "apns", &tok("k4-remove"), "k4member").expect("device");
        let body = serde_json::json!({ "deviceId": id }).to_string();
        let member = PushCallCtx { session_sid: None, owner: false, via_web: false };
        let r = dispatch_post_ctx(DEVICE_REMOVE_PATH, body.as_bytes(), "k4member", &member);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("admin_only"), "{}", r.body);
        assert!(push_devices::get_device(&id).expect("get").is_some(), "a refused remove leaves the row");

        let owner = PushCallCtx { session_sid: None, owner: true, via_web: false };
        let v = ok_json(dispatch_post_ctx(DEVICE_REMOVE_PATH, body.as_bytes(), "owner", &owner));
        assert_eq!(v["removed"], true);
        assert_eq!(v["deviceId"], id.as_str());
        assert!(push_devices::get_device(&id).expect("get").is_none(), "the row is gone");
        assert!(k2_core::push_device_keys::get_key(&id).expect("key").is_none());

        let r = dispatch_post_ctx(DEVICE_REMOVE_PATH, body.as_bytes(), "owner", &owner);
        assert_eq!(r.status, "404 Not Found", "an unknown id is loud: {}", r.body);
        let r = dispatch_post_ctx(DEVICE_REMOVE_PATH, b"{}", "owner", &owner);
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    }

    /// K5: `k2 push devices --json` shows each row's token fingerprint,
    /// never the token.
    #[test]
    fn device_list_shows_the_token_fingerprint_never_the_token() {
        let id = did("k5-fp");
        let t = tok("k5-fp");
        push_devices::upsert_device(&id, "apns", &t, "owner").expect("device");
        let list = ok_json(handle_owner_get(DEVICES_PATH, true));
        let row = list["devices"].as_array().expect("devices").iter().find(|d| d["deviceId"] == id.as_str()).expect("row").clone();
        assert_eq!(row["tokenFingerprint"], push_devices::token_fingerprint(&t).as_str());
        assert!(!list.to_string().contains(&t), "the token never appears");
        push_devices::remove_device(&id).expect("cleanup");
    }

    /// `GET /cli/push/log` is the owner's and GET-only: refused without the
    /// owner (handler, GET chain), 405 on POST, and classified GET/Owner
    /// with no POST row (so the dispatcher 405s a POST before auth).
    #[test]
    fn push_log_route_is_owner_only_and_get_only() {
        let params = HashMap::new();
        let r = handle_log_get(&params, false);
        assert_eq!(r.status, "403 Forbidden");
        assert!(r.body.contains("owner_only"), "{}", r.body);
        assert_eq!(dispatch(LOG_PATH, &params).expect("claimed").status, "403 Forbidden");
        assert_eq!(dispatch_post(LOG_PATH, b"{}", "owner").status, "405 Method Not Allowed");
        let row = crate::routes::route_policy::lookup(LOG_PATH).expect("classified");
        assert_eq!(row.get, Some(crate::routes::route_policy::Floor::Owner));
        assert_eq!(row.post, None);
        assert!(!crate::routes::route_policy::post_allowed(LOG_PATH));
    }

    /// Answers 200 with the S0 marker; `results` marks the device sent.
    struct LogRelay;

    impl k2_core::push::DispatchSender for LogRelay {
        fn post(
            &self,
            _url: &str,
            _auth: &k2_core::push::GatewayAuth,
            body: &serde_json::Value,
        ) -> Result<k2_core::push::GatewayResponse, k2_core::push::PushError> {
            let results: Vec<serde_json::Value> = body["devices"]
                .as_array()
                .expect("devices")
                .iter()
                .map(|d| serde_json::json!({ "token": d["token"], "sent": true, "dead": false }))
                .collect();
            Ok(k2_core::push::GatewayResponse { call_voip: false, call_aps: false,
                status: 200,
                body: serde_json::json!({ "ok": true, "results": results }).to_string(),
                s0: true,
                s1: false,
                s2: false,
            })
        }
    }

    /// A real dispatch lands in the ring and `k2 push log` reads it back,
    /// filtered by device, with no preview, title, conversation id or token.
    #[test]
    fn push_log_route_reads_the_ring_and_never_content() {
        use k2_core::push::{GatewayConfig, ThreadMsgKind, ThreadPush};
        let id = format!("{}-push-log-route", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let token = format!("tok-LOGROUTE-{}", uuid::Uuid::new_v4().simple());
        let device = push_devices::PushDevice {
            device_id: id.clone(),
            platform: "apns".into(),
            token: token.clone(),
            username: "owner".into(),
            created_at: 1,
            updated_at: 1,
            last_seen_at: 1,
            previews: true,
            voip_token: None,
        };
        let cloud = K2Cloud::with_config(
            GatewayConfig {
                url: format!("https://push-log-{}.k2.dev", uuid::Uuid::new_v4().simple()),
                tunnel: None,
                shared_token: Some("shared-LOGROUTE-secret".into()),
                subdomain: "logroute-sub".into(),
            },
            Arc::new(LogRelay),
        );
        let event = PushEvent::ThreadPost(ThreadPush {
            agent_name: "TitleLogRouteAgent".into(),
            conversation_id: "conv-logroute-1".into(),
            addr: "addr-logroute/x".into(),
            seq: 3,
            project_id: "proj-logroute".into(),
            msg_kind: ThreadMsgKind::Choice,
            count: 1,
            principal: "owner".into(),
            device_usernames: vec!["owner".into()],
            unread_total: "2".into(),
            waiting_total: "1".into(),
            avatar_rev: String::new(),
            agent_color: String::new(),
            preview: "ZEBRA-logroute-preview-text".into(),
            msg: None,
            budget: k2_core::push::ThreadBudget::Thread,
        });
        cloud
            .dispatch_in_mode(&event, "bk-logroute-0123", std::slice::from_ref(&device), k2_core::push::e2e::PushE2eMode::Off)
            .expect("dispatch");

        let mut params = HashMap::new();
        params.insert("device".to_string(), id.clone());
        let v = ok_json(handle_log_get(&params, true));
        assert_eq!(v["cap"], 200);
        assert_eq!(v["device"], &id[..8]);
        let rows = v["attempts"].as_array().expect("attempts");
        assert_eq!(rows.len(), 1, "{v}");
        let a = &rows[0];
        assert_eq!(a["device"], &id[..8]);
        assert_eq!(a["kind"], "thread_card");
        assert_eq!(a["lane"], "legacy");
        assert!(a["bytes"].as_u64().expect("bytes") > 0);
        assert!(a["key"].is_null());
        assert_eq!(a["status"], 200);
        assert!(a["error"].is_null());
        assert_eq!(a["path"], "shared");
        assert_eq!(a["relay"], "s0");
        assert_eq!(a["vendor"], "sent");
        assert!(a["ms"].is_u64() && a["atMs"].is_i64());
        // `deviceId` works too; another device's filter is empty.
        let mut by_id = HashMap::new();
        by_id.insert("deviceId".to_string(), id.clone());
        assert_eq!(ok_json(handle_log_get(&by_id, true))["attempts"].as_array().expect("rows").len(), 1);
        let mut other = HashMap::new();
        other.insert("device".to_string(), "zzzzzzzz-none".to_string());
        assert!(ok_json(handle_log_get(&other, true))["attempts"].as_array().expect("rows").is_empty());

        // Never content or tokens, filtered or not.
        let all = handle_log_get(&HashMap::new(), true);
        for body in [handle_log_get(&params, true).body, all.body] {
            for f in [
                "ZEBRA",
                "logroute-preview",
                "TitleLogRouteAgent",
                "conv-logroute",
                "addr-logroute",
                "proj-logroute",
                "LOGROUTE",
                &token,
                "bk-logroute",
                "logroute-sub",
                "push-log-route",
            ] {
                assert!(!body.contains(f), "push log carries {f:?}: {body}");
            }
        }
    }

    /// 0.46.9: `k2 push log` shows device changes next to the sends. A
    /// register, the phone's unregister and the owner's remove each leave
    /// one `events` row with its reason; never the token.
    #[test]
    fn push_log_route_shows_device_changes_with_their_reason() {
        let short = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
        let id = format!("{short}-push-log-events");
        let t = tok("log-events");
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "fcm", "token": t }),
            "owner",
        ));
        let v = ok_json(post_json("/cli/push/unregister-device", serde_json::json!({ "deviceId": id }), "owner"));
        assert_eq!(v["removed"], true);
        ok_json(post_json(
            "/cli/push/register-device",
            serde_json::json!({ "deviceId": id, "platform": "fcm", "token": t }),
            "owner",
        ));
        ok_json(post_json(DEVICE_REMOVE_PATH, serde_json::json!({ "deviceId": id }), "owner"));

        let mut params = HashMap::new();
        params.insert("device".to_string(), id.clone());
        let resp = handle_log_get(&params, true);
        let v = ok_json(handle_log_get(&params, true));
        assert_eq!(v["eventsCap"], 200);
        let got: Vec<(String, String)> = v["events"]
            .as_array()
            .expect("events")
            .iter()
            .map(|e| (e["action"].as_str().expect("action").to_string(), e["reason"].as_str().expect("reason").to_string()))
            .collect();
        let want: Vec<(String, String)> = [("add", "register"), ("remove", "phone_off"), ("add", "register"), ("remove", "owner_remove")]
            .iter()
            .map(|(a, r)| (a.to_string(), r.to_string()))
            .collect();
        assert_eq!(got, want, "{v}");
        let e = &v["events"][0];
        assert_eq!(e["device"], short.as_str());
        assert_eq!(e["platform"], "fcm");
        assert_eq!(e["login"], "owner");
        assert!(e["session"].is_null(), "the owner token has no session");
        assert_eq!(e["token"], push_devices::token_fingerprint(&t).as_str());
        assert!(e["app"].is_null());
        assert!(!resp.body.contains(&t), "never the token: {}", resp.body);
    }
}

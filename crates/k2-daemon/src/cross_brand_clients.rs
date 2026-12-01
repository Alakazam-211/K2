//! Cross-brand sign-in (0.46.20): "Let other K5-family apps connect"
//! (Settings → Policies, beside the server connections).
//!
//! Every brand of the app (ours, and each partner's white-label build) is
//! the same code. A person who runs one brand's app can add a server of
//! another brand and sign in to it, when that server's Owner allows it:
//!
//! - The switch is the server setting `crossBrandClients` (`AppSettings::
//!   cross_brand_clients`): off by default in every brand (no brand file
//!   sets it), Owner only, and turning it ON needs the desktop confirm (the
//!   write carries [`CONFIRM_KEY`]; the app sends it after its dialog, the
//!   CLI never does). Each flip is audited; turning it off ends every
//!   session another brand's app opened through the sign-in address.
//! - On: `/boot-status` (every view, the public ones included) carries
//!   `signIn {edge, brand, productName}`: the host of this server's own
//!   sign-in edge, `<label>.app.<zone>` for its public host
//!   `<label>.<zone>`, and its brand. Off: nothing extra, byte for byte as
//!   before.
//! - A client of another brand reads it, checks the edge against its OWN
//!   built-in list of zones our relays serve (never this answer), and sends
//!   the login through the edge, which signs it for this server's
//!   edge-only gate. The login body says which brand's app sent it
//!   (`app`); a login through the edge from another brand's app is let in
//!   only while the switch is on, and its session is marked
//!   (`connect_users::create_session_for`).
//!
//! The server's own accounts and roles still decide everything: another
//! brand's app gets no extra rights. A login with no `app` (an older client,
//! the server's own apps) is treated as today.

use k2_core::app_settings::AppSettings;
use k2_core::product_name;

/// The setting's wire name.
pub const SETTING_KEY: &str = "crossBrandClients";

/// What the desktop app adds to a write that turns the switch on, after
/// the person confirmed it there. Never stored.
pub const CONFIRM_KEY: &str = "crossBrandClientsConfirmed";

/// The error code a write that turns the switch on without the desktop
/// confirm gets (400).
pub const CONFIRM_REQUIRED: &str = "confirm_required";

/// The error code a login from another brand's app gets while the switch
/// is off (403).
pub const OTHER_APPS_OFF: &str = "other_apps_off";

/// The Access Audit event of a flip.
pub const AUDIT_SWITCH: &str = "cross_brand_clients.switch";

/// The ids of our own brands (crates/k2-brand `ours::OUR_IDS`): an app of
/// one of them on a server of another is not "another brand's app".
const OUR_BRAND_IDS: &[&str] = &["k2", "k5", "k5-preview"];

/// `signIn` in `/boot-status`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInAdvert {
    /// The sign-in edge's host, `<label>.app.<zone>` (no scheme, no port).
    pub edge: String,
    /// This server's brand id.
    pub brand: &'static str,
    /// This server's product name, for the sign-in screen.
    pub product_name: &'static str,
}

/// The sign-in edge host for a server whose public host is `host`
/// (`<label>.<zone>`): `<label>.app.<zone>`, the rule every client checks.
/// `None` when the host isn't one label under a zone of two or more labels,
/// when the label is `app` or `www` (the edge's own names), or when the
/// host is under this brand's box zone and the brand's edge zone isn't
/// `app.<that zone>` (then the rule would name an address that isn't this
/// server's edge, so nothing is advertised).
pub fn edge_for_host(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let (label, zone) = host.split_once('.')?;
    let label_ok = !label.is_empty()
        && label.len() <= 63
        && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label != "app"
        && label != "www";
    let zone_ok = zone.contains('.')
        && zone.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if !label_ok || !zone_ok {
        return None;
    }
    if zone == k2_core::hosts::PRIMARY_ZONE && k2_core::hosts::APP_ZONE != format!("app.{zone}") {
        return None;
    }
    Some(format!("{label}.app.{zone}"))
}

/// The advertisement for `/boot-status`: `Some` only while the switch is
/// on and this server has a public host whose edge the rule can name.
pub fn advert(settings: &AppSettings) -> Option<SignInAdvert> {
    advert_for(settings.cross_brand_clients, crate::boot_status::public_host().as_deref())
}

/// [`advert`] from its two inputs (tests).
pub fn advert_for(on: bool, public_host: Option<&str>) -> Option<SignInAdvert> {
    if !on {
        return None;
    }
    let edge = edge_for_host(public_host?)?;
    Some(SignInAdvert { edge, brand: k2_core::brand::BRAND_ID, product_name: k2_core::brand::PRODUCT_NAME })
}

/// The brand id in a login body's `app`, when it names another brand's
/// app than this server's: `None` for no `app` (older clients, the
/// server's own apps), this server's own brand, and one of our brands on a
/// server of ours. A claim that isn't a plain id (`[a-z0-9-]`, 1 to 32) is
/// another brand's, as `"unknown"`: it is never let in while the switch is
/// off.
pub fn other_app(app: Option<&str>) -> Option<String> {
    other_app_for(app, k2_core::brand::BRAND_ID, k2_core::brand::IS_OURS)
}

/// [`other_app`] for a server of brand `server_brand` (tests).
pub fn other_app_for(app: Option<&str>, server_brand: &str, server_is_ours: bool) -> Option<String> {
    let raw = app?.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }
    let plain = raw.len() <= 32 && raw.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !plain {
        return Some("unknown".to_string());
    }
    if raw == server_brand || (server_is_ours && OUR_BRAND_IDS.contains(&raw.as_str())) {
        return None;
    }
    Some(raw)
}

/// What a login may do, decided before the password is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginGate {
    /// As today: the server's own app, an older client, or a login that
    /// didn't come through the sign-in edge.
    Own,
    /// Another brand's app through the edge, switch on: let in, session
    /// marked with the brand.
    Other(String),
    /// Another brand's app through the edge, switch off: refused.
    Refused,
}

/// The gate for a login whose body says `app`, `via_edge` when it carried a
/// valid edge signature, with the switch `on`.
pub fn login_gate(app: Option<&str>, via_edge: bool, on: bool) -> LoginGate {
    if !via_edge {
        return LoginGate::Own;
    }
    match other_app(app) {
        None => LoginGate::Own,
        Some(brand) if on => LoginGate::Other(brand),
        Some(_) => LoginGate::Refused,
    }
}

/// The 403 for [`LoginGate::Refused`].
pub fn refused_response() -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": {
            "code": OTHER_APPS_OFF,
            "hint": "this server hasn't turned on sign-in from other brands' apps; its owner can turn it on in Settings",
        } })
        .to_string(),
    }
}

/// Check a settings write's `crossBrandClients` and take the confirm key
/// out of it. Turning the switch on (`true` while it is off) needs
/// [`CONFIRM_KEY`] `true` in the same write: the desktop's confirm. Off,
/// and on while already on, need nothing. A value that isn't a boolean is
/// a 400.
pub fn check_write(partial: &mut serde_json::Value, currently_on: bool) -> Result<(), crate::cli_response::CliResponse> {
    let confirmed = partial.as_object_mut().and_then(|o| o.remove(CONFIRM_KEY)) == Some(serde_json::Value::Bool(true));
    let Some(v) = partial.get(SETTING_KEY) else { return Ok(()) };
    let Some(want) = v.as_bool() else {
        return Err(crate::cli_response::CliResponse::bad_request(format!("{SETTING_KEY} is true or false")));
    };
    if want && !currently_on && !confirmed {
        return Err(crate::cli_response::CliResponse {
            status: "400 Bad Request",
            content_type: "application/json",
            body: serde_json::json!({ "error": {
                "code": CONFIRM_REQUIRED,
                // No "owner", "admin", "refused" … here: the CLIs read those words
                // as a refusal (exit 3); this is a usage answer (exit 2).
                "hint": concat!("turning this on needs a confirm in the ", product_name!(), " app: Settings → Policies → Let other K5-family apps connect"),
            } })
            .to_string(),
        });
    }
    Ok(())
}

/// After a write or a reset: when the switch changed, one Access Audit line
/// naming `by`; off also ends every session another brand's app opened
/// (counted in the audit line). Returns how many sessions ended.
pub fn after_write(was_on: bool, now_on: bool, by: &str) -> usize {
    if was_on == now_on {
        return 0;
    }
    let ended = if now_on { 0 } else { k2_core::connect_users::revoke_other_app_sessions() };
    let outcome = if now_on { "on".to_string() } else { format!("off ended={ended}") };
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_SWITCH, by, outcome, "-", "-", "cli"));
    ended
}

#[cfg(test)]
#[path = "cross_brand_clients_tests.rs"]
mod tests;

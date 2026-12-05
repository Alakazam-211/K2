//! The zone voice's TURN names are under, and what the relay says about it.
//!
//! The relay (k2-connect #87 for k2.dev and k5.dev, #88 for a partner's own
//! delegated label zone) picks a box's TURN names from the zone its label
//! is under and RETURNS them: `PUT /turn/dns/<label>` answers the direct
//! name (`turn-<label>.<zone>`), the names list's `turn` is the tunnel name
//! (`turn.<label>.<zone>`). The daemon never builds a TURN name to ask
//! for: it asks with the bare label, then uses the host it was given (the
//! CSR's one SAN, Sew's TURN domain, the served check).
//!
//! - **Box TURN zone** ([`k2_core::tunnel::names::box_turn_zone`]): the held
//!   names list's primary zone, ours or a partner's; with no list, our
//!   build's platform zone. A box with none (a brand that isn't ours that
//!   holds no list yet) is refused before any call ([`TURN_NOT_IN_ZONE`]).
//! - **Relay refusals** ([`ZONE_REFUSALS`]): voice off for the zone, the
//!   zone inactive or disabled, the name not assigned, the zone or the
//!   certificate register unreadable, the DNS write failed. Each is its own
//!   code with plain words that name neither our zones nor our product
//!   (a partner build shows them as they are), and the relay's own code.
//!   The last one is kept in the voice record, so the preflight says it
//!   (a `warn` row: the next install asks the relay again).

use serde_json::{json, Value};

use super::ops::CpError;
use super::supervisor::{no, Env, Fail};
use super::voice::{self, VoiceState};
use k2_core::brand::{CLI_NAME, LOGIN_NAME};

/// The code TURN gets when the box has no zone to be named in at all (a
/// brand that isn't ours, holding no names list yet).
pub const TURN_NOT_IN_ZONE: &str = "turn_not_in_zone";

/// The code the tunnel tier gets when the names list names no TURN host
/// for a partner's zone (voice off there, or the name below Pro).
pub const TURN_NOT_ASSIGNED: &str = "turn_host_not_assigned";

/// The relay's zone refusals of a TURN DNS or certificate request: (the
/// relay's code, ours, our HTTP status, what it means in plain words).
pub const ZONE_REFUSALS: [(&str, &str, u16, &str); 7] = [
    (
        "zone_voice_off",
        "turn_zone_voice_off",
        403,
        "voice calls are not turned on for this server's zone yet. Whoever runs the zone asks for them to be turned on; then run the install again",
    ),
    (
        "zone_inactive",
        "turn_zone_inactive",
        409,
        "this server's zone is not active for voice yet (its set-up is not complete). Try again once it is",
    ),
    (
        "name_not_assigned",
        "turn_name_not_assigned",
        403,
        "this server's name is not assigned in its zone yet, so it gets no voice (TURN) name there",
    ),
    (
        "zone_disabled",
        "turn_zone_disabled",
        403,
        "voice (TURN) names are not served for this server's zone yet. Nothing was changed; try again later",
    ),
    (
        "zone_unavailable",
        "turn_zone_unavailable",
        503,
        "the control plane could not read this server's zone just now. Nothing was changed; try again in a few minutes",
    ),
    (
        "register_off",
        "turn_register_off",
        503,
        "the control plane is not issuing voice (TURN) certificates for this server's zone just now. Try again later",
    ),
    (
        "dns_failed",
        "turn_dns_failed",
        502,
        "the control plane could not write this server's voice (TURN) DNS record just now. Try again in a few minutes",
    ),
];

/// The refusal for the relay's `code`, if it is one of [`ZONE_REFUSALS`].
pub fn zone_refusal(step: &str, e: &CpError) -> Option<Fail> {
    let &(relay, code, status, words) = ZONE_REFUSALS.iter().find(|r| r.0 == e.code)?;
    let mut f = no(code, status, format!("{step}: {words} (the control plane answered {relay})"));
    f.extra = Some(json!({"connect": {"status": e.status, "code": e.code}}));
    Some(f)
}

/// Whether `code` (ours) is one of [`ZONE_REFUSALS`].
pub fn is_zone_refusal(code: &str) -> bool {
    ZONE_REFUSALS.iter().any(|r| r.1 == code)
}

/// The box TURN zone, the stored names list loaded first.
pub fn box_turn_zone() -> Option<String> {
    k2_core::tunnel::names::ensure_loaded();
    k2_core::tunnel::names::box_turn_zone()
}

/// Why no TURN name is asked for, or `None` when one may be: only a box
/// with no TURN zone at all is refused here, before any DNS, key or
/// certificate call. Our zones and a partner's own zone ask the relay,
/// which decides.
pub fn refusal() -> Option<Fail> {
    refusal_for(box_turn_zone().as_deref())
}

pub fn refusal_for(zone: Option<&str>) -> Option<Fail> {
    if zone.is_some() {
        return None;
    }
    Some(no(
        TURN_NOT_IN_ZONE,
        409,
        format!(
            "TURN certificate: this server holds no names from {LOGIN_NAME} yet, so it has no zone for voice calls' TURN names. \
             {CLI_NAME} tunnel status shows when it does; then try again"
        ),
    ))
}

/// The preflight's `turn_zone` row: `fail` for a box with no TURN zone;
/// else `warn` with the relay's last zone refusal, when one is recorded;
/// none otherwise (the preflight reads as before).
pub fn check(env: &Env) -> Option<Value> {
    if let Some(f) = refusal() {
        return Some(row("fail", f.code, &f.hint));
    }
    let st = voice::load(env);
    let r = st.turn_refusal.as_ref()?;
    Some(row("warn", r["code"].as_str().unwrap_or(""), r["hint"].as_str().unwrap_or("")))
}

fn row(status: &str, detail: &str, hint: &str) -> Value {
    json!({"id": "turn_zone", "status": status, "detail": detail, "hint": hint})
}

/// After a TURN DNS or certificate step: remember a zone refusal (in `st`
/// and on disk, so a caller that saves its own copy later keeps it), or
/// forget the last one when the step succeeded. Any other failure leaves
/// it as it was.
pub fn note(env: &Env, st: &mut VoiceState, f: Option<&Fail>) {
    let rec = match f {
        Some(f) if is_zone_refusal(f.code) => Some(
            json!({"code": f.code, "hint": f.hint, "connect": f.extra.as_ref().map(|x| x["connect"].clone()), "at": env.ops.now()}),
        ),
        Some(_) => return,
        None => None,
    };
    if rec.is_none() && st.turn_refusal.is_none() {
        return;
    }
    st.turn_refusal = rec.clone();
    voice::update(env, |s| s.turn_refusal = rec);
}

/// The host the relay returned for this box's direct TURN name, checked for
/// shape only: one label that starts `turn-`, directly under the box TURN
/// zone (so a partner box never takes a name under k2.dev or k5.dev). The
/// label itself is the relay's; nothing is compared with a built name.
pub fn returned_direct_host(answer: &Value) -> Result<String, Fail> {
    let host = answer.get("host").and_then(Value::as_str).unwrap_or("");
    let zone = box_turn_zone().ok_or_else(|| refusal_for(None).expect("no zone"))?;
    let first = host.strip_suffix(zone.as_str()).and_then(|h| h.strip_suffix('.'));
    let ok = first.is_some_and(|l| l.starts_with("turn-") && l.len() > 5 && !l.contains('.') && dns_label_ok(l));
    if !ok {
        return Err(no("turn_failed", 502, format!("TURN DNS answered host {host:?}, not a turn-<label> name under this server's zone {zone}")));
    }
    Ok(host.to_string())
}

fn dns_label_ok(l: &str) -> bool {
    l.len() <= 63 && l.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') && !l.ends_with('-')
}

// Sew is hosted on Linux servers only; the tests enable it through the real staging
// step with Unix paths (`/…/sew-….tar.gz`, which Windows calls relative and refuses).
#[cfg(all(test, unix))]
#[path = "voice_zone_tests.rs"]
mod tests;

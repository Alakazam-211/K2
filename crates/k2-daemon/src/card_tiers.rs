//! Permission card tiers (prd-permission-card-tiers-v1 §3): the daemon's
//! side of the two new switches.
//!
//! - `cardTiers` (the build switch, owner-only, default off; env force-on
//!   `K2_CARD_TIERS=1`): everything tier-related sits behind it. Off, K2
//!   behaves as before the tiers, except that every card answer is written
//!   to the answer record (`k2_core::card_answers`).
//! - `generalCards` (the server's general-tier switch, owner-only, default
//!   on): an agent may ask its own person while it and the agent's own
//!   `agents_can_ask_person` (0339, default 1) are on.
//!
//! **The move-over (§3.2) writes no data.** The old pair is the admin pair,
//! unchanged; the general pair defaults on everywhere. The boot order is
//! fixed (PT-A11): the 0.46.11 permission-cards pass
//! (`permission_default::boot`), then the admin sync, then [`boot`] reads
//! `generalCards` and `cardTiers`. A person's later off is stored and
//! sticks (nothing ever writes either key but a person).

use k2_core::permission::gate;

/// The Access Audit event for a tier switch flip.
pub const AUDIT_SWITCH: &str = "card-tiers-switch";

/// What [`boot`] read, and whether the admin switch was already synced
/// when it did (PT-A11's order, pinned by T-MIG-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TiersBoot {
    pub tiers: bool,
    pub general: bool,
    /// `permission::gate::server_on()` at the moment `generalCards` was
    /// read: the 0.46.11 pass and the admin sync ran first.
    pub admin_at_read: bool,
}

/// Sync the two settings into the gate. Runs after
/// `permission_default::boot` (PT-A11): use [`boot_sequence`].
pub fn boot() -> TiersBoot {
    let admin_at_read = gate::server_on();
    let s = k2_core::app_settings::load();
    gate::set_tiers_switch(s.card_tiers);
    gate::set_general_switch(s.general_cards);
    TiersBoot { tiers: gate::tiers_on(), general: s.general_cards, admin_at_read }
}

/// The daemon's boot order for the card switches, fixed (§3.2, PT-A11):
/// the 0.46.11 permission-cards pass and the admin sync
/// (`permission_default::boot`), then [`boot`].
pub fn boot_sequence() -> (k2_core::app_settings::PermissionCardsDefault, TiersBoot) {
    let admin = crate::permission_default::boot();
    let tiers = boot();
    (admin, tiers)
}

/// Sync both settings after a settings write or reset. A flip of the
/// effective `cardTiers` (env force-on included) or of `generalCards`
/// writes one Access Audit line and publishes a settings frame, so every
/// connected client re-reads `/boot-status` (§8.3). Returns whether
/// anything flipped.
pub fn sync(card_tiers: bool, general_cards: bool, by: &str) -> bool {
    let tiers_before = gate::tiers_on();
    let general_before = gate::general_server_on();
    gate::set_tiers_switch(card_tiers);
    gate::set_general_switch(general_cards);
    let tiers_after = gate::tiers_on();
    let general_after = gate::general_server_on();
    let mut flipped = false;
    if tiers_before != tiers_after {
        audit(by, &format!("cardTiers {}", on_off(tiers_after)));
        flipped = true;
    }
    if general_before != general_after {
        audit(by, &format!("generalCards {}", on_off(general_after)));
        flipped = true;
    }
    if flipped {
        publish(tiers_after, general_after);
    }
    flipped
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

fn audit(by: &str, outcome: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_SWITCH, by, outcome, "-", "-", "cli"));
}

/// The settings frame: clients re-read `/boot-status` (where
/// `card-tiers-v1` / `cards-general-v1` come and go).
pub fn publish(tiers: bool, general: bool) {
    k2_core::agent_hooks::emit(
        k2_core::agent_hooks::HookEvent::SyncSettings,
        serde_json::json!({
            "cardTiers": tiers,
            "generalCards": general,
            "feature": k2_core::permission::TIERS_FEATURE_KEY,
            "rehandshake": true,
        }),
    );
}

/// The `/boot-status` keys of the tiers (§8.3), in a fixed order. All of
/// them sit behind `cardTiers` (§3.1: "everything tier-related … the
/// `/boot-status` keys"), so the off-goldens stay byte-identical. The
/// answer record's read routes (`/cli/cards/answers*`) answer in every
/// state; `card-answers-v1` advertises them once the tiers are on, and is
/// listed always from the flip release.
pub fn feature_keys() -> Vec<&'static str> {
    if !gate::tiers_on() {
        return Vec::new();
    }
    let mut out = vec![k2_core::permission::TIERS_FEATURE_KEY];
    if gate::general_server_on() {
        out.push(k2_core::permission::GENERAL_FEATURE_KEY);
    }
    out.push(k2_core::permission::ANSWERS_FEATURE_KEY);
    out
}

#[cfg(test)]
#[path = "card_tiers_tests.rs"]
mod tests;

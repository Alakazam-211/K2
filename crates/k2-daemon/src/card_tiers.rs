//! Permission card tiers (prd-permission-card-tiers-v1 §3): the daemon's
//! side of the two new switches.
//!
//! - `cardTiers` (owner-only, default on from 0.46.20, not in Settings;
//!   env force-on `K2_CARD_TIERS=1`): everything tier-related sits behind
//!   it. Off, K2 behaves as before the tiers, except that every card
//!   answer is written to the answer record (`k2_core::card_answers`). An
//!   existing server is moved over once at boot ([`boot`]: the 0.46.20
//!   pass, a person's recorded off kept), with one owner notice.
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
    /// What the 0.46.20 "on by default" pass did ([`notify`] takes it).
    pub default_pass: CardTiersDefault,
}

use k2_core::app_settings::CardTiersDefault;

/// The owner's one notice when the 0.46.20 pass turned the tiers on.
pub const NOTICE_TITLE: &str = "Two kinds of card";

/// The notice body: what changed, what didn't, where the switches are.
pub const NOTICE_BODY: &str = concat!(
    "Agents' cards now come in two kinds, each with its own switch for the server and for each agent. ",
    "General cards: an agent asks you choices, secrets and similar questions about your own things (as before); on for every agent. ",
    "Admin permission cards: an agent asks you or an admin to change a setting it can't change itself; each agent keeps exactly the switch it had. ",
    "Every answer is kept in the card answer record. ",
    "To change them: Settings → Access → Permission Cards (the whole server), or Settings → Workspaces / Agents → <agent> → Permissions (one agent), or `",
    k2_core::cli_name!(),
    " permission general off`."
);

/// The Access Audit line the pass writes when it turns the tiers on.
pub const AUDIT_DEFAULT_ON: &str = "cardTiers on (on by default from 0.46.20)";

/// Who the pass writes as (Access Audit `user`, the notice's agent name).
const BY: &str = "k2";

/// True when the Access Audit's last `cardTiers` line (`card-tiers-switch`,
/// written by [`sync`] on every flip a settings write or reset makes) says
/// a person turned the tiers off. No line, or an unreadable audit, is
/// "can't tell" (false).
pub fn audit_says_turned_off() -> bool {
    let lines = match k2_core::auth_audit::read_all() {
        Ok(lines) => lines,
        Err(e) => {
            k2_core::log_debug!("[card-tiers] default pass: the Access Audit can't be read ({e}); treated as no off on record");
            return false;
        }
    };
    lines
        .iter()
        .rev()
        .filter(|l| l["event"] == AUDIT_SWITCH)
        .filter_map(|l| l["outcome"].as_str())
        .find(|o| o.starts_with("cardTiers "))
        .is_some_and(|o| o == "cardTiers off")
}

/// Sync the two settings into the gate, after the 0.46.20 one-time pass.
/// Runs after `permission_default::boot` (PT-A11): use [`boot_sequence`].
pub fn boot() -> TiersBoot {
    let admin_at_read = gate::server_on();
    // The tie-breaker must be readable: with the Access Audit unreadable a
    // person's recorded off can't be told from a preview's stored false, so
    // nothing is written and the pass runs again at the next boot.
    let audit_readable = match k2_core::auth_audit::read_all() {
        Ok(_) => true,
        Err(e) => {
            k2_core::log_debug!("ERROR [card-tiers] default pass deferred: the Access Audit can't be read ({e})");
            false
        }
    };
    let pass = if audit_readable { k2_core::app_settings::apply_card_tiers_default(&audit_says_turned_off) } else { Ok(CardTiersDefault::Deferred) };
    let default_pass = match pass {
        Ok(o) => o,
        Err(e) => {
            // Nothing was written: the stored value stands, and the pass
            // tries again on the next boot.
            k2_core::log_debug!("ERROR [card-tiers] default pass: {e}");
            CardTiersDefault::AlreadyApplied
        }
    };
    if default_pass == CardTiersDefault::TurnedOn {
        audit(BY, AUDIT_DEFAULT_ON);
    }
    let s = k2_core::app_settings::load();
    gate::set_tiers_switch(s.card_tiers);
    gate::set_general_switch(s.general_cards);
    gate::set_card_for_switch(s.card_for_preview);
    TiersBoot { tiers: gate::tiers_on(), general: s.general_cards, admin_at_read, default_pass }
}

/// After the database is up: the owner's one notice, only when [`boot`]
/// turned the tiers on. Returns whether it filed one.
pub fn notify(outcome: CardTiersDefault) -> bool {
    if outcome != CardTiersDefault::TurnedOn {
        return false;
    }
    match crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], BY, NOTICE_TITLE, NOTICE_BODY) {
        Ok(_) => true,
        Err(e) => {
            k2_core::log_debug!("ERROR [card-tiers] the two-kinds notice: {e}");
            false
        }
    }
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
    // §3.3: with the tiers on, general off (or the tiers turning on over a
    // general off) closes every agent's pending general cards.
    if tiers_after && !general_after && (general_before || !tiers_before) {
        crate::general_cards::close_for_switch_off(None, by);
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

/// The vault as the answer record's anchor store (§7.2): each head goes into the vault's MAC'd audit chain as
/// `card_answers_anchor` by the system actor `card_answers`, consumer
/// `"<seq>:<hash>"`. A locked or closed vault refuses; the record counts
/// the rows not yet anchored.
struct VaultAnchors {
    /// A test's own vault; `None` (the daemon) uses the daemon's vault.
    vault: Option<std::sync::Arc<k2_vault::LocalVault>>,
}

impl VaultAnchors {
    /// The daemon's anchors, in the daemon's vault.
    fn daemon() -> Self {
        Self { vault: None }
    }

    /// Tests: the same anchors in the test's own vault.
    #[cfg(test)]
    pub(crate) fn with_vault(vault: std::sync::Arc<k2_vault::LocalVault>) -> Self {
        Self { vault: Some(vault) }
    }

    /// This sink's own vault when it has one, else the daemon's
    /// (`crate::vault::get()`).
    fn vault(&self) -> Result<std::sync::Arc<k2_vault::LocalVault>, k2_vault::VaultError> {
        match &self.vault {
            Some(v) => Ok(std::sync::Arc::clone(v)),
            None => crate::vault::get(),
        }
    }
}

const ANCHOR_ACTOR: &str = "card_answers";

impl k2_core::card_answers::AnchorSink for VaultAnchors {
    fn write(&self, seq: i64, hash: &str) -> Result<(), String> {
        let vault = self.vault().map_err(|e| e.to_string())?;
        // `anchored_note` moves the vault's generation (the Steward's F1): a
        // vault file restored from before this anchor opens in rollback.
        vault
            .anchored_note(k2_core::card_answers::ANCHOR_ACTION, &k2_vault::Actor::System(ANCHOR_ACTOR.into()), &format!("{seq}:{hash}"))
            .map_err(|e| e.to_string())
    }

    fn read(&self) -> k2_core::card_answers::AnchorRead {
        use k2_core::card_answers::AnchorRead;
        let Ok(vault) = self.vault() else { return AnchorRead::Unavailable };
        // An older vault file than the box's anchor (restored, or swapped
        // back): its anchors can't be trusted (the Steward's F1).
        if vault.in_rollback() {
            return AnchorRead::Broken;
        }
        // The header-checking path: a vault audit log cut at its end fails
        // here (`verify_audit_chain` walks only the rows that are there).
        if !vault.audit_log_checked() {
            return AnchorRead::Broken;
        }
        match vault.audit_consumers(k2_core::card_answers::ANCHOR_ACTION, &k2_vault::Actor::System(ANCHOR_ACTOR.into())) {
            Ok(rows) => AnchorRead::Anchors(
                rows.iter()
                    .filter_map(|c| {
                        let (seq, hash) = c.split_once(':')?;
                        Some((seq.parse().ok()?, hash.to_string()))
                    })
                    .collect(),
            ),
            Err(e) if e.code == "tamper" || e.code.contains("tamper") => AnchorRead::Broken,
            Err(_) => AnchorRead::Unavailable,
        }
    }
}

/// Daemon boot: install the vault anchor sink, and a tick that anchors
/// the head when an append couldn't (the vault was locked or not open
/// yet). Every append anchors on its own; the tick only catches up, and
/// only while the card tiers are on.
pub fn start_anchors() {
    k2_core::card_answers::set_anchor_sink(Some(std::sync::Arc::new(VaultAnchors::daemon())));
    std::thread::Builder::new()
        .name("card-answers-anchor".into())
        .spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            if !gate::tiers_on() {
                continue;
            }
            if let Some(db) = k2_core::db::try_shared() {
                let conn = db.lock();
                k2_core::card_answers::anchor_head(&conn);
            }
        })
        .map(|_| ())
        .unwrap_or_else(|e| k2_core::log_debug!("ERROR [card-answers] anchor tick: {e}"));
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

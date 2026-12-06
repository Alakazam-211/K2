//! Antigravity usage (research-antigravity-usage-v1; Rosson 2026-12-05):
//! the server's two switches as Admin cards (card tiers: a server setting).
//!
//! - `usage.antigravity-tokens` (+ `-off`): "Read Antigravity token history"
//!   (`usageAntigravityTokens`, off by default): the token ledger reads
//!   agy's conversation files on this computer for the tokens page.
//! - `usage.antigravity-limits` (+ `-on`): "Show Antigravity limits"
//!   (`usageAntigravityLimits`, on by default): the daemon runs the person's
//!   own `agy usage --json` at most every 15 minutes for the usage bar.
//!
//! An agent's `k2 usage antigravity tokens on` / `limits off` reaches
//! `POST /cli/usage/antigravity/set`, which refuses every passport
//! `owner_only`; the walls in `walls::ROWS` turn that into the matching
//! card. The twins (`-off`, `-on`) are asked only, as every twin is. Both keys are in `settings_routes::OWNER_ONLY_KEYS`, so the
//! Owner answers, both ways. On Allow: `usage_routes::antigravity_set_as`
//! as the person who clicked, at their current role (the route's owner
//! check runs again); exactly that one key is written.

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, Proof, SettingsRef, Undo, Wall, WallCoverage, WallMatch,
    WallMethod, Words,
};
use k2_core::product_name;
use serde_json::json;

use super::switches::{applied, check_state};
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::settings_routes::SettingsActor;

pub(crate) const TOKENS_ON: &str = "usage.antigravity-tokens";
pub(crate) const TOKENS_OFF: &str = "usage.antigravity-tokens-off";
pub(crate) const LIMITS_OFF: &str = "usage.antigravity-limits";
pub(crate) const LIMITS_ON: &str = "usage.antigravity-limits-on";

/// The route an agent's `k2 usage antigravity …` hits.
pub(crate) const SET_ROUTE: &str = crate::usage_routes::ANTIGRAVITY_SET;

/// Settings → Language Models → Usage (page `token-usage`).
pub(crate) const SETTINGS: SettingsRef = SettingsRef { page: "token-usage", path: "Settings → Language Models → Usage → Antigravity" };

const TOKENS_SETTING: &str = "Read Antigravity token history";
const LIMITS_SETTING: &str = "Show Antigravity limits";

/// The wall both walled cards share: the set route's `owner_only`.
/// `walls::ROWS` tells them apart by the body.
const SET_WALL: &[Wall] = &[Wall { matches: WallMatch::Code { status: 403, code: "owner_only" }, route_prefix: SET_ROUTE, method: WallMethod::Post, params: &[] }];

pub(crate) static ANTIGRAVITY_TOKENS: ActionSpec = ActionSpec {
    id: TOKENS_ON,
    area: Area::Misc,
    params: &[],
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: TOKENS_SETTING,
        what_changes: concat!("Turn on ", "Read Antigravity token history", ": ", product_name!(), " reads Antigravity's conversation files on this server for the tokens page"),
        consequences: concat!(
            product_name!(),
            " opens agy's own history files on this server read-only and counts the tokens and models of each request, per workspace, beside Claude, Codex and Grok. Nothing leaves this server, no message text is kept, and agy's sign-in is never touched. Turn it off any time in Settings → Language Models → Usage."
        ),
        scope: "this server",
        duration: "until someone turns it off",
        retry: "run your command again",
    },
    undo: Undo::Twin { action: TOKENS_OFF },
    settings: SETTINGS,
    walls: SET_WALL,
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

pub(crate) static ANTIGRAVITY_TOKENS_OFF: ActionSpec = ActionSpec {
    id: TOKENS_OFF,
    area: Area::Misc,
    params: &[],
    floor: Floor::Owner,
    direction: Direction::Tighten,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: TOKENS_SETTING,
        what_changes: concat!("Turn off ", "Read Antigravity token history", " on this server"),
        consequences: concat!(product_name!(), " stops reading Antigravity's history files. Antigravity requests already counted stay on the tokens page."),
        scope: "this server",
        duration: "until someone turns it on again",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[],
    coverage: WallCoverage::None,
    form: None,
    machine_hints: &[],
};

pub(crate) static ANTIGRAVITY_LIMITS_OFF: ActionSpec = ActionSpec {
    id: LIMITS_OFF,
    area: Area::Misc,
    params: &[],
    floor: Floor::Owner,
    direction: Direction::Tighten,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: LIMITS_SETTING,
        what_changes: concat!("Turn off ", "Show Antigravity limits", " on this server"),
        consequences: concat!(product_name!(), " stops running agy usage, and Antigravity's 5-hour and weekly limits leave the usage bar."),
        scope: "this server",
        duration: "until someone turns it on again",
        retry: "run your command again",
    },
    undo: Undo::Twin { action: LIMITS_ON },
    settings: SETTINGS,
    walls: SET_WALL,
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

pub(crate) static ANTIGRAVITY_LIMITS_ON: ActionSpec = ActionSpec {
    id: LIMITS_ON,
    area: Area::Misc,
    params: &[],
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: LIMITS_SETTING,
        what_changes: concat!("Turn on ", "Show Antigravity limits", ": ", product_name!(), " runs your own agy usage at most every 15 minutes"),
        consequences: concat!(
            product_name!(),
            " runs the agy on this server, as you and with your own sign-in, at most every 15 minutes and only when something changed, and shows Antigravity's 5-hour and weekly limits (Gemini and Claude/GPT apart) in the usage bar. It never calls Google itself and never reads agy's sign-in."
        ),
        scope: "this server",
        duration: "until someone turns it off",
        retry: "run your command again",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[],
    coverage: WallCoverage::None,
    form: None,
    machine_hints: &[],
};

fn tokens_on() -> bool {
    k2_core::app_settings::load().usage_antigravity_tokens
}

fn limits_on() -> bool {
    k2_core::app_settings::load().usage_antigravity_limits
}

fn check_tokens_on(_ctx: &Ctx) -> Check {
    check_state(true, tokens_on())
}
fn check_tokens_off(_ctx: &Ctx) -> Check {
    check_state(false, tokens_on())
}
fn check_limits_off(_ctx: &Ctx) -> Check {
    check_state(false, limits_on())
}
fn check_limits_on(_ctx: &Ctx) -> Check {
    check_state(true, limits_on())
}

/// `{key: on}` through the set route's own entry, as the person who clicked.
fn write(who: &Answerer, key: &str, on: bool) -> crate::cli_response::CliResponse {
    let (actor, by) = super::ci_preview::actor_of(who);
    let body = json!({ key: on }).to_string();
    crate::usage_routes::antigravity_set_as(body.as_bytes(), actor == SettingsActor::Owner, &by)
}

fn apply_tokens_on(_ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    applied(&write(who, "tokens", true), "Read Antigravity token history is on: Antigravity requests show on the tokens page after the next scan (within 15 minutes).")
}
fn apply_tokens_off(_ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    applied(&write(who, "tokens", false), format!("Read Antigravity token history is off. Turn it back on in {}.", SETTINGS.path))
}
fn apply_limits_off(_ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    applied(&write(who, "limits", false), format!("Show Antigravity limits is off. Turn it back on in {}.", SETTINGS.path))
}
fn apply_limits_on(_ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    applied(&write(who, "limits", true), "Show Antigravity limits is on: the usage bar shows them after the next check.")
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &ANTIGRAVITY_TOKENS, check: check_tokens_on, apply: apply_tokens_on },
        Registered { spec: &ANTIGRAVITY_TOKENS_OFF, check: check_tokens_off, apply: apply_tokens_off },
        Registered { spec: &ANTIGRAVITY_LIMITS_OFF, check: check_limits_off, apply: apply_limits_off },
        Registered { spec: &ANTIGRAVITY_LIMITS_ON, check: check_limits_on, apply: apply_limits_on },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "antigravity_usage_tests.rs"]
mod tests;

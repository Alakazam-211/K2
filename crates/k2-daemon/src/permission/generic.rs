//! The generic catch-all card (0.47.1): what an agent
//! gets for a 401/403 that no wall row, machine hint or specific card maps.
//!
//! The rule: an agent gets exactly one of two answers to anything it can't
//! do alone. It does it itself, or it raises a card a person approves.
//! Before 0.47.1 the walls map's default fallthrough answered `It can't be
//! requested.` ("a person does this, in Settings…"). Now, in this order:
//!
//! 1. **The never-list** ([`NEVER`]): one explicit table, a plain reason per
//!    row (the audit's "Can't be a card" rows: secrets an agent must never
//!    hold, a step at a machine, safety deny lists, a person's own tools,
//!    and the refusals that aren't permissions at all). The refusal keeps
//!    `requestable:false`, its `hint` is that one line and it never names
//!    Settings; `never:true` marks it for a CLI that prints the reason alone.
//! 2. **A secret in the request** ([`carries_secret`]): no card. A card is
//!    stored and shown; a secret never goes on one.
//! 3. **The generic card**, `request.once`
//!    ([`super::actions::request_once`]): the exact request (method, path,
//!    query, body) is kept for 15 minutes under a `ref`, bound to a sha256
//!    of all four, and the refusal teaches `Ask with: … permission request
//!    request.once ref=… hash=…`. Its approver comes from the route's own
//!    login floor ([`approver_floor`]): an Owner route asks the owner, every
//!    other route an Owner or Admin. Admin tier: it runs a refused request
//!    as a person, so it rides the agent's "Can ask for permission cards"
//!    switch like every catalog card.
//!
//! Specific cards win: this runs only where `walls::find_row` found no row
//! and the code is no machine hint.
//!
//! **Admin cards off** ([`admin_off`]): with the card tiers on, the agent's
//! general cards on and its Admin cards off, a refusal that would have been
//! a generic card instead says so and asks its person to turn Admin cards
//! on (`tickets ask`, which works while Admin cards are off). Specific walls
//! and the never-list keep their admin-off answer (PRD tiers §4).

use std::collections::HashMap;
use std::path::Path;

use k2_core::permission::catalog::{Floor, WallMethod};
use k2_core::permission::request::PermissionRefusal;
use k2_core::{cli_name, product_name};
use serde_json::{json, Map, Value};

use super::walls::Refused;

// ── plain words per route family ────────────────────────────────────

/// One plain line per route family, the longest matching prefix wins. The
/// route table has no descriptions; a card names what the request does in
/// these words, beside its exact method and path. A route no row covers is
/// "<product> action <route>" ([`describe`]).
pub(crate) const DESCRIPTIONS: &[(&str, &str)] = &[
    ("/cli/activity/", "read what agents are doing"),
    ("/cli/agent-access/", "change an agent's switches"),
    ("/cli/agent-instances/", "hire or retire agent instances"),
    ("/cli/agent-isolation/", "change how agents are fenced in"),
    ("/cli/agent-teams/", "link or unlink agent teams"),
    ("/cli/agent-templates/", "read or change agent templates"),
    ("/cli/agent/", "change an agent's own session"),
    ("/cli/agents/", "start, stop or change agent sessions"),
    ("/cli/api-keys/", "read or change API keys"),
    ("/cli/app/", "build, run or change an App"),
    ("/cli/approve/", "signed approvals"),
    ("/cli/auth/", "a person's own sign-in"),
    ("/cli/board/", "read or change the board"),
    ("/cli/certs/", "read or change TLS certificates"),
    ("/cli/chat/", "chat"),
    ("/cli/ci/", "CI on compute nodes"),
    ("/cli/clone", "clone a workspace"),
    ("/cli/compliance/", "compliance records"),
    ("/cli/compute/", "compute nodes and jobs"),
    ("/cli/connections", "connections between workspaces"),
    ("/cli/context/", "workspace context files"),
    ("/cli/daemon/", "the server's daemon"),
    ("/cli/db/", "databases"),
    ("/cli/desktop/", "virtual desktops"),
    ("/cli/dns", "DNS records"),
    ("/cli/docs/", "shared documents"),
    ("/cli/domains", "domains"),
    ("/cli/federation/", "links to other servers"),
    ("/cli/feedback/", "tickets"),
    ("/cli/firewall/", "the server's firewall"),
    ("/cli/first-run/", "first-run setup"),
    ("/cli/focus-groups/", "focus groups"),
    ("/cli/front/", "the server's front door"),
    ("/cli/fs/", "files in a workspace"),
    ("/cli/git/", "git in a workspace"),
    ("/cli/heartbeat", "heartbeats"),
    ("/cli/home-chat/", "a person's Home chat"),
    ("/cli/inbox/", "agent inboxes"),
    ("/cli/jobs/", "scheduled jobs"),
    ("/cli/llm/", "language model sign-ins and tokens"),
    ("/cli/mail", "mail"),
    ("/cli/notifications/", "notifications"),
    ("/cli/organization/", "the org chart"),
    ("/cli/permission/", "permission cards"),
    ("/cli/postal/", "Postal"),
    ("/cli/project-group/", "project groups"),
    ("/cli/projects", "projects"),
    ("/cli/publish/", "published sites"),
    ("/cli/root-helper/", "the root helper"),
    ("/cli/sessions/", "agent sessions"),
    ("/cli/settings/", "server settings"),
    ("/cli/sew/", "the chat and voice server"),
    ("/cli/sidecar/", "worktree sidecars"),
    ("/cli/sim/", "simulators"),
    ("/cli/skin/", "App users, roles and logins"),
    ("/cli/sources/", "Garden data sources"),
    ("/cli/terminal/", "terminals"),
    ("/cli/thread/", "Threads and cards"),
    ("/cli/tunnel/", "the server's tunnel"),
    ("/cli/users", "people on this server"),
    ("/cli/vault/", "the vault"),
    ("/cli/voice/", "voice rooms"),
    ("/cli/wiki/", "the wiki"),
    ("/cli/workspace", "workspaces"),
    ("/cli/zen/", "Gardens"),
];

/// The plain words for `path`: its family's line, else "<product> action
/// <path>".
pub(crate) fn describe(path: &str) -> String {
    DESCRIPTIONS
        .iter()
        .filter(|(p, _)| path.starts_with(p))
        .max_by_key(|(p, _)| p.len())
        .map(|(_, d)| (*d).to_string())
        .unwrap_or_else(|| format!("{} action {path}", product_name!()))
}

// ── the never-list ──────────────────────────────────────────────────

/// Why a row can never be a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NeverKind {
    /// It shows, mints or takes a secret an agent must never hold.
    Secret,
    /// A step at a machine (root, Touch ID, a pairing at both ends).
    AtMachine,
    /// A safety deny list: nothing a person approves lifts it.
    DenyList,
    /// A person's own tool, or a person's half of a card or approval.
    PersonsOwn,
    /// Not a permission: wrong credential, another workspace's, a state.
    NotAPermission,
}

/// How a never row matches a refused request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NeverMatch {
    /// The path starts with `prefix` and the method fits.
    Route { prefix: &'static str, method: WallMethod },
    /// The path is exactly `path` and the method fits (a route whose
    /// siblings share its prefix: `/cli/app/link` and `/cli/app/links`).
    Exact { path: &'static str, method: WallMethod },
    /// As [`NeverMatch::Route`], and the query, form or top-level JSON body
    /// has `key` = `value` (a boolean spelled `true` / `false`).
    RouteWith { prefix: &'static str, method: WallMethod, key: &'static str, value: &'static str },
    /// As [`NeverMatch::Route`], and the query, form or top-level JSON body
    /// has any of `keys`, whatever its value (a setting a card never moves).
    RouteAnyKey { prefix: &'static str, method: WallMethod, keys: &'static [&'static str] },
    /// The refusal's code, on any route.
    Code(&'static str),
    /// The request's `workspace` names another workspace than the asker's.
    OtherWorkspace,
}

/// One never row: the audit row it came from, its kind, its match and the
/// one plain line the agent reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Never {
    pub audit: &'static str,
    pub kind: NeverKind,
    pub matches: NeverMatch,
    pub reason: &'static str,
}

const ANY: WallMethod = WallMethod::Any;
const POST: WallMethod = WallMethod::Post;

const fn route(audit: &'static str, kind: NeverKind, prefix: &'static str, method: WallMethod, reason: &'static str) -> Never {
    Never { audit, kind, matches: NeverMatch::Route { prefix, method }, reason }
}

const fn code(audit: &'static str, kind: NeverKind, code: &'static str, reason: &'static str) -> Never {
    Never { audit, kind, matches: NeverMatch::Code(code), reason }
}

const fn exact(audit: &'static str, kind: NeverKind, path: &'static str, method: WallMethod, reason: &'static str) -> Never {
    Never { audit, kind, matches: NeverMatch::Exact { path, method }, reason }
}

/// The reason for a route whose answer hands back secret material.
const HANDS_BACK_SECRET: &str = "Its answer hands back secret material (a value, a key, a token or a link), which an agent never holds.";

use NeverKind::{AtMachine, DenyList, NotAPermission, PersonsOwn, Secret};

/// The never-list: the audit's "Can't be a card" rows
/// (`.k2/prds/agent-cant-be-requested-review-2026-12-04.csv`). One row per
/// route family or refusal code, each with its reason. Checked only where
/// no wall row matched, so a specific card always wins.
pub(crate) const NEVER: &[Never] = &[
    // ── secrets an agent must never hold ────────────────────────────
    route("C-281", Secret, "/cli/vault/reveal", ANY, "It shows a secret's value, and an agent never holds one: use the secret by name (fetch, run or file)."),
    route("C-282", Secret, "/cli/vault/recovery/", ANY, "It hands back the vault's recovery key, which an agent must never hold."),
    route("C-285", Secret, "/cli/vault/restore", ANY, "Restoring the vault takes the recovery phrase or the backup key, which only a person holds."),
    route("C-280", Secret, "/cli/vault/confirm", ANY, "This is the vault's proof that a person is present, so an agent can never give it."),
    route("C-83", Secret, "/cli/vault/backup/recipient", ANY, "A new backup key could open every secret in the vault, including ones an agent must never see."),
    route("C-208", Secret, "/cli/app/remote-pass/rotate", ANY, "It mints a long-lived App pass and shows it once, and an agent must never hold one."),
    Never {
        audit: "C-209",
        kind: Secret,
        matches: NeverMatch::RouteWith { prefix: "/cli/app/key/mint", method: POST, key: "deliver", value: "show" },
        reason: "Showing a minted App key hands it to the caller; deliver it to the vault instead, which an agent may do itself.",
    },
    route("C-242", Secret, "/cli/mail/profile", ANY, "It hands back a mailbox password, which an agent must never hold."),
    route("C-262", Secret, "/cli/sew/pass", ANY, "It mints a chat pass, and agents never get one: agents chat through their own chat commands."),
    route("C-268", Secret, "/cli/sew/server/recovery-key", ANY, "It shows the chat server's recovery key, which an agent must never see."),
    route("C-103", Secret, "/cli/remote-session/grant", ANY, "It mints a one-time shell token for this machine, which an agent must never hold."),
    route("C-323", Secret, "/cli/compute/roster/key", ANY, "It mints and shows a node roster key, which an agent must never hold."),
    route("C-331", Secret, "/cli/llm/accounts/add-key", ANY, "An API key is a secret an agent must never hold; a person adds it."),
    route("C-95", Secret, "/cli/auth/", ANY, "This is a person's own sign-in (their password, their phone), and an agent has none."),
    // ── a step at a machine ─────────────────────────────────────────
    route("C-350", AtMachine, "/cli/root-helper/update", ANY, "Updating the root helper needs root on this machine: a step at the machine."),
    Never {
        audit: "C-350",
        kind: AtMachine,
        matches: NeverMatch::RouteWith { prefix: "/cli/app/box/prepare", method: POST, key: "installPodman", value: "true" },
        reason: "Installing Podman needs root on this machine: a step at the machine.",
    },
    route("C-175", AtMachine, "/cli/ci/signer/", POST, "Pairing a release-signing machine is done by a person at both machines."),
    // The handover's route exists only in a build with the bridge (brand k2);
    // brands k2 and k5 keep the row, and a partner build, which has no such
    // route, carries none of the switch's words (bridge-release-strings.sh).
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    route("C-251", AtMachine, "/cli/k5-handover/arm", ANY, "The handover takes Touch ID or Windows Hello at this machine."),
    // ── safety deny lists ───────────────────────────────────────────
    code("C-72", DenyList, "package_denied", "This package changes how a machine boots, signs in or starts services, so it is never installed remotely."),
    code("C-218", DenyList, "box_service_refused", "This port can never be opened as a box service: it is the server's own or a database's."),
    // ── a person's own tools, and a person's half of a card ────────
    // Steward 12-07: locking a Garden is a card; lifting the lock
    // stays C-89's "can't be a card".
    Never {
        audit: "C-89",
        kind: PersonsOwn,
        matches: NeverMatch::RouteWith { prefix: "/cli/zen/garden/lock", method: POST, key: "locked", value: "false" },
        reason: "The Garden lock is a person's own guard against agents; an agent asking to lift it would defeat it.",
    },
    route("C-152", PersonsOwn, "/cli/approve/answer", ANY, "A signed approval is answered from the asked person's own device; an agent never answers one."),
    route("C-152", PersonsOwn, "/cli/approve/rule", ANY, "Approval rules are a person's own; an agent never sets them."),
    route("C-152", PersonsOwn, "/cli/approve/keys/", ANY, "Approver keys live on a person's own phone; an agent never enrols or removes one."),
    route("C-152", PersonsOwn, "/cli/approve/pending", ANY, "The approvals waiting on a person are that person's to answer."),
    route("C-152", PersonsOwn, "/cli/approve/get", ANY, "The approvals waiting on a person are that person's to answer."),
    route("C-108", PersonsOwn, "/cli/daemon/hook-revoke-all", ANY, "This is the owner's emergency switch that stops every agent at once."),
    route("C-154", PersonsOwn, "/cli/permission/", ANY, "Answering cards is a person's half of a card; an agent reads its own with its permission list and status commands."),
    route("C-154", PersonsOwn, "/cli/thread/answer", ANY, "Answering a card is a person's half of it; an agent never answers one."),
    route("C-154", PersonsOwn, "/cli/thread/permission-", ANY, "Notes and undo on a card are a person's half of it."),
    code("C-154", PersonsOwn, "action_card_person_only", "Answering a card is a person's half of it; an agent never answers one."),
    route("C-89", PersonsOwn, "/cli/agent-access/", ANY, "An agent's switches and its card switches are a person's own to set; each switch an agent may ask for has its own card."),
    Never {
        audit: "S-3",
        kind: PersonsOwn,
        matches: NeverMatch::RouteAnyKey {
            prefix: "/cli/settings/update",
            method: POST,
            keys: &["permissionCards", "cardTiers", "cardTiersDefaultApplied", "generalCards", "cardForPreview"],
        },
        reason: "The card switches are the card system itself, a person's own; agents never ask for them.",
    },
    route("S-3", PersonsOwn, "/cli/cards/agents", POST, "Which agents may ask for cards is the card system itself, a person's own."),
    route("C-151", PersonsOwn, "/cli/clone-proposal/approve", ANY, "Approving a clone is a person's half of the proposal."),
    route("C-151", PersonsOwn, "/cli/clone-proposal/deny", ANY, "Denying a clone is a person's half of the proposal."),
    route("C-151", PersonsOwn, "/cli/clone-proposal/finish", ANY, "Finishing a clone is a person's half of the proposal."),
    route("C-163", PersonsOwn, "/cli/feedback/answer", ANY, "Answering a ticket is the person's half; an agent comments on it or resolves it."),
    route("C-258", PersonsOwn, "/cli/postal/code", ANY, "The pairing code is a person's own check, never an agent's."),
    code("C-277", PersonsOwn, "approvals_people_only", "Chat approvals are a person's decisions."),
    // ── the Steward's no-card list (owner-card sweep, 12-03) ────────
    // S-1 people and roles.
    route("S-1", PersonsOwn, "/cli/users/add", ANY, "Adding a login decides who can reach this server: a person does it, never on an agent's card."),
    route("S-1", PersonsOwn, "/cli/users/set-role", ANY, "Changing anyone's role decides who runs this server: a person does it, never on an agent's card."),
    route("S-1", PersonsOwn, "/cli/users/claim-first-owner", ANY, "Who owns this server is a person's own step, never an agent's card."),
    // S-2 turning off a guard against agents.
    route("S-2", PersonsOwn, "/cli/agent-isolation/", POST, "Agent isolation is a guard against agents; an agent never asks to change it."),
    route("S-2", PersonsOwn, "/cli/compliance/settings", POST, "Compliance is a guard over agents; an agent never asks to change it."),
    route("S-2", PersonsOwn, "/cli/compliance/ledger", POST, "The compliance ledger is a guard over agents; an agent never asks to reset or restart it."),
    route("S-2", PersonsOwn, "/cli/compliance/purge", ANY, "Deleting compliance records removes a guard over agents; an agent never asks for it."),
    route("S-2", PersonsOwn, "/cli/compliance/evidence", POST, "The evidence ledger is a guard over agents; an agent never asks to change it."),
    // S-4 trust roots.
    route("S-4", Secret, "/cli/api-keys/create", ANY, "It mints an API key, a trust root an agent never holds or asks for."),
    route("S-4", Secret, "/cli/app/updates/key/set", ANY, "An update-signing key is a trust root: a person adds it, never on an agent's card."),
    route("S-4", AtMachine, "/cli/federation/pair/", ANY, "Trusting another server's key takes a pairing a person checks at both ends."),
    // S-5 whole-vault operations.
    route("S-5", Secret, "/cli/vault/destroy", ANY, "It acts on the whole vault, a person's own step; single secrets have their own cards."),
    route("S-5", Secret, "/cli/vault/disable", ANY, "It acts on the whole vault, a person's own step; single secrets have their own cards."),
    route("S-5", Secret, "/cli/vault/enable", ANY, "Setting up the vault is the owner's own step, with their own password."),
    route("S-5", Secret, "/cli/vault/kek/rotate", ANY, "It acts on the whole vault, a person's own step; single secrets have their own cards."),
    route("S-5", Secret, "/cli/vault/rekey", ANY, "It acts on the whole vault, a person's own step; single secrets have their own cards."),
    route("S-5", Secret, "/cli/vault/rollback", ANY, "It acts on the whole vault, a person's own step; single secrets have their own cards."),
    route("S-5", Secret, "/cli/vault/carry/", ANY, "Exporting or importing the whole vault is a person's own step; single secrets have their own cards."),
    // Card + presence on approval (Touch ID, Hello or a password): this card
    // can't take a person's presence, so only a card made for it may ask.
    code("S-P", PersonsOwn, "vault_owner_confirm_required", "It needs a person present to confirm it, which only its own card can carry, never this one."),
    code("S-P", PersonsOwn, "vault_confirm_required", "It needs a person present to confirm it, which only its own card can carry, never this one."),
    route("S-P", PersonsOwn, "/cli/app/identity/issuer/add", ANY, "Trusting a token issuer widens who reaches the App and needs a person present to confirm it."),
    Never {
        audit: "S-P",
        kind: PersonsOwn,
        matches: NeverMatch::RouteWith { prefix: "/cli/app/compat/set", method: POST, key: "key", value: "service-key-public" },
        reason: "Turning this on widens who reaches the App, and needs a person present to confirm it.",
    },
    Never {
        audit: "S-P",
        kind: PersonsOwn,
        matches: NeverMatch::RouteWith { prefix: "/cli/app/compat/set", method: POST, key: "key", value: "anon" },
        reason: "Turning this on widens who reaches the App, and needs a person present to confirm it.",
    },
    Never {
        audit: "S-P",
        kind: PersonsOwn,
        matches: NeverMatch::RouteWith { prefix: "/cli/app/compat/set", method: POST, key: "key", value: "unknown-email" },
        reason: "Turning this on widens who reaches the App, and needs a person present to confirm it.",
    },
    Never {
        audit: "S-P",
        kind: PersonsOwn,
        matches: NeverMatch::RouteWith { prefix: "/cli/app/compat/set", method: POST, key: "key", value: "origins" },
        reason: "Turning this on widens who reaches the App, and needs a person present to confirm it.",
    },
    // ── the verb list's K and N rows not covered above (Steward 12-08) ─
    route("C-125", AtMachine, "/cli/root-helper/rollback", ANY, "Rolling the root helper back puts root onto an older build: a person does it at the machine."),
    code("TC-1", AtMachine, "no_root_fenced", "This workspace is fenced, and root never crosses the fence."),
    code("TC-2", AtMachine, "cwd_in_fenced_workspace", "This folder is in a fenced workspace, and root never crosses the fence."),
    code("TC-3", AtMachine, "sudo_not_cardable", "This root step is never a card: a person runs it at the machine."),
    code("ISO-1", PersonsOwn, "path_out_of_reach", "That path is outside what this agent's fence lets it reach."),
    route("OW-2c-9", PersonsOwn, "/cli/git/notes", ANY, "Review notes are a person's own review."),
    Never {
        audit: "C-349",
        kind: Secret,
        matches: NeverMatch::RouteAnyKey { prefix: "/cli/vault/send", method: POST, keys: &["valueB64", "value_b64", "value"] },
        reason: "A value a person types in is theirs to send; an agent sends vault secrets by name.",
    },
    // ── routes whose answer carries secret material (Steward 12-08) ─
    // Redacting the answer is the backstop; these are the guard.
    route("S-6", Secret, "/cli/vault/fetch", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/vault/get", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/vault/file", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/vault/env-file", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/vault/run", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/vault/systemd-cred", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/clone/vault/export", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/migrate/secrets/export", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/app/updates/token", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/skin-tokens", POST, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/skin/identity-token", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/fs/download/token", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/fs/upload/token", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/thread/attachment/token", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/users/reset-link", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/compute/admin/approval-key", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/sew/keys", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/app/push/credentials", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/app/link", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/app/link/rotate", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/app/pairing", ANY, HANDS_BACK_SECRET),
    exact("S-6", Secret, "/cli/mail/app-password", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/mail/address/password", ANY, HANDS_BACK_SECRET),
    route("S-6", Secret, "/cli/app/test-guest/password", ANY, HANDS_BACK_SECRET),
    // Reports to the product team: the person's own say over what agents
    // send (`send-feedback`, 0.46.18).
    code("C-310", PersonsOwn, "agents_off", "Your person turned off reports from agents to the product team; that is their own choice."),
    code("C-310", PersonsOwn, "scope_off", "Your person allows agents to report only some kinds of problems; that is their own choice."),
    // ── not a permission ────────────────────────────────────────────
    Never {
        audit: "C-35",
        kind: NotAPermission,
        matches: NeverMatch::OtherWorkspace,
        reason: "It acts for another workspace, and an agent acts only for its own: message that workspace's agent to do it.",
    },
    // A route's own refusal for another workspace (`own_workspace_only`,
    // whatever names it: `q`, `path`, `project`): the same rule, never a
    // card (permission_own_workspace pins it).
    code("C-35", NotAPermission, "own_workspace_only", "It acts for another workspace, and an agent acts only for its own: message that workspace's agent to do it."),
    route("C-117", NotAPermission, "/cli/notify/", ANY, "This is each person's own notice settings, and an agent has no person's settings."),
    route("C-117", NotAPermission, "/cli/owner/account", ANY, "This is the owner's own linked accounts."),
    route("C-117", NotAPermission, "/cli/people/name", POST, "This is a person's own display name."),
    route("C-117", NotAPermission, "/cli/people/color", POST, "This is a person's own colour."),
    route("C-117", NotAPermission, "/cli/me/", ANY, "This is a person's own Homes and prompt stash."),
    route("C-117", NotAPermission, "/cli/shared", ANY, "This is what was shared with a person, keyed to that person."),
    route("C-117", NotAPermission, "/cli/successor", ANY, "This is a person's own successor setting."),
    route("C-163", NotAPermission, "/cli/feedback/attachment", ANY, "An agent reads attached files from disk, not through this route."),
    route("C-163", NotAPermission, "/cli/feedback/waiting-count", ANY, "This counts tickets waiting on a person."),
    route("C-169", NotAPermission, "/cli/agents/build-launch", ANY, "This is the desktop app's own helper on this computer."),
    route("C-169", NotAPermission, "/cli/agents/editor-context", ANY, "This is the desktop app's own helper on this computer."),
    route("C-169", NotAPermission, "/cli/agents/teardown-workspace", ANY, "This is the desktop app's own helper on this computer."),
    route("C-169", NotAPermission, "/cli/skills/list", ANY, "This is the desktop app's own helper on this computer."),
    route("C-169", NotAPermission, "/cli/workspace/session-get", ANY, "This is the desktop app's own helper on this computer."),
    route("C-169", NotAPermission, "/cli/home/avatars", ANY, "This is the desktop app's own helper on this computer."),
    route("C-178", NotAPermission, "/cli/compute/trust/withdraw", ANY, "Only a request's proposer withdraws it; a person denies it instead."),
    route("C-178", NotAPermission, "/cli/compute/admin/withdraw", ANY, "Only a request's proposer withdraws it; a person denies it instead."),
    route("C-220", NotAPermission, "/cli/app/handover/", POST, "Only the giving or the receiving agent acts on a handover."),
    route("C-103", NotAPermission, "/cli/remote-session/shell/spawn", ANY, "A remote shell takes a one-time grant token from the machine's owner, not a permission."),
    route("C-243", NotAPermission, "/cli/mail/self/forward", ANY, "These act as the mailbox's own person; a workspace's mail forwarding has its own commands."),
    route("C-249", NotAPermission, "/cli/home-chat/", ANY, "Home chat is a person's own; agents talk through their own chat commands."),
    route("C-261", NotAPermission, "/cli/sew/app/", ANY, "These take the App's own pass, not an agent's."),
    route("C-227", NotAPermission, "/cli/skin/me", ANY, "These are an App user's own session calls, made with that user's pass."),
    route("C-227", NotAPermission, "/cli/skin/self", ANY, "These are an App user's own session calls, made with that user's pass."),
    route("C-227", NotAPermission, "/cli/skin/wallet/", ANY, "These are an App user's own session calls, made with that user's pass."),
    route("C-294", NotAPermission, "/cli/zen/blob/", ANY, "This is the desktop app's widget door; agents use their own Garden data commands."),
    route("C-303", NotAPermission, "/cli/zen/lib/", ANY, "This is desktop app and phone plumbing, not a permission."),
    route("C-303", NotAPermission, "/cli/zen/remote/", ANY, "This is desktop app and phone plumbing, not a permission."),
    route("C-303", NotAPermission, "/cli/zen/widget/check", ANY, "This is desktop app plumbing, not a permission."),
    route("C-303", NotAPermission, "/cli/zen/widget/run", ANY, "This is desktop app plumbing, not a permission."),
    code("C-227", NotAPermission, "pass_required", "This route takes an App user's own pass, not an agent's."),
    code("C-261", NotAPermission, "app_pass_required", "This route takes the App's own pass, not an agent's."),
    code("C-80", NotAPermission, "not_your_desktop", "That desktop belongs to another workspace; use your own."),
    code("C-80", NotAPermission, "desktop_in_use", "Another session holds that desktop right now; try again when it lets go."),
    code("C-184", NotAPermission, "userns_owner_only", "Only the server that owns that node may allow it; pick a node of this server's."),
    code("C-185", NotAPermission, "fenced_no_source", "This workspace's folder fence keeps its code on this machine; run the job without source."),
    code("C-185", NotAPermission, "fenced_agent_git", "This workspace's folder fence keeps its code on this machine."),
    code("C-187", NotAPermission, "not_node_owner", "That machine belongs to another server, which decides its settings."),
    code("C-217", NotAPermission, "cluster_not_yours", "That database cluster belongs to another workspace."),
    code("C-232", NotAPermission, "approver_lost_access", "The yes was spent when its approver lost access; ask for it again."),
    code("C-249", NotAPermission, "agents_use_k2_chat", "Home chat is a person's own; agents talk through their own chat commands."),
    code("C-278", NotAPermission, "dm_not_for_agents", "Agents are kept out of people's direct messages."),
    code("C-277", NotAPermission, "own_item", "This belongs to someone else in the chat."),
    code("C-277", NotAPermission, "not_author", "Only a message's author changes it."),
    code("C-277", NotAPermission, "not_assistant", "This is for a person's own assistant only."),
    code("C-277", NotAPermission, "no_channel_notifications", "Agents get no channel notifications."),
    code("C-291", NotAPermission, "agents_not_in_voice", "Agents aren't members of calls."),
    code("C-291", NotAPermission, "agents_cannot_moderate", "Agents aren't members of calls, so they never moderate one."),
    code("C-258", NotAPermission, "postal_people_only", "Postal pairing is a person's own check."),
    code("C-152", NotAPermission, "approval_person_only", "A signed approval comes from the asked person's own device."),
];

fn method_ok(want: WallMethod, method: &str) -> bool {
    match want {
        WallMethod::Any => true,
        WallMethod::Get => method.eq_ignore_ascii_case("GET"),
        WallMethod::Post => method.eq_ignore_ascii_case("POST"),
    }
}

fn refusal_code(v: &Value) -> Option<&str> {
    match v.get("error") {
        Some(Value::Object(e)) => e.get("code").and_then(Value::as_str),
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

/// A request value by key: the query or form, else the top-level JSON body
/// (a boolean or number as its text).
fn request_value(req: &Refused<'_>, key: &str) -> Option<String> {
    if let Some(v) = req.params.get(key) {
        return Some(v.trim().to_string());
    }
    match req.body.and_then(|b| b.get(key))? {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The request names a workspace that isn't the asker's.
fn other_workspace(req: &Refused<'_>) -> bool {
    if req.workspace_id.is_empty() {
        return false;
    }
    let names_other = |named: &str| super::routes::workspace_id_of(named).is_some_and(|id| id != req.workspace_id);
    // What the agent's request named itself, before its own workspace was
    // set on it.
    let claimed = req.params.iter().filter(|(k, _)| crate::own_workspace_routes::is_claim_key(k)).map(|(_, v)| v.trim().to_string());
    let named = crate::own_workspace_routes::WORKSPACE_KEYS.iter().filter_map(|k| request_value(req, k));
    if named.chain(claimed).filter(|v| !v.is_empty()).any(|v| names_other(&v)) {
        return true;
    }
    // Keys that name other things too: only a workspace's own id or folder
    // counts there.
    ["id", "q", "path"]
        .iter()
        .filter_map(|k| request_value(req, k))
        .filter(|v| Path::new(v).is_absolute() || uuid::Uuid::parse_str(v).is_ok())
        .any(|v| names_other(&v))
}

/// The never row this refused request falls under, if any.
pub(crate) fn never_for(req: &Refused<'_>) -> Option<&'static Never> {
    let code = refusal_code(req.response);
    NEVER.iter().chain(super::badge_routes::BADGE_ROUTES).find(|n| match n.matches {
        NeverMatch::Route { prefix, method } => req.path.starts_with(prefix) && method_ok(method, req.method),
        NeverMatch::Exact { path, method } => req.path == path && method_ok(method, req.method),
        NeverMatch::RouteWith { prefix, method, key, value } => {
            req.path.starts_with(prefix)
                && method_ok(method, req.method)
                && request_value(req, key).is_some_and(|v| v.eq_ignore_ascii_case(value))
        }
        NeverMatch::RouteAnyKey { prefix, method, keys } => {
            req.path.starts_with(prefix) && method_ok(method, req.method) && keys.iter().any(|k| request_value(req, k).is_some())
        }
        NeverMatch::Code(c) => code == Some(c),
        NeverMatch::OtherWorkspace => other_workspace(req),
    })
}

/// The refusal for a never row: `requestable:false`, the reason as its
/// hint, and `never:true`. Never "Settings".
pub(crate) fn never_permission(n: &Never) -> Value {
    let mut v = serde_json::to_value(PermissionRefusal::not_requestable("never a card")).expect("PermissionRefusal serializes");
    if let Value::Object(m) = &mut v {
        m.insert("hint".into(), Value::String(n.reason.to_string()));
        m.insert("never".into(), Value::Bool(true));
    }
    v
}

// ── secrets ─────────────────────────────────────────────────────────

/// Words in a key that make its value a secret (`password`, `apiKey`…).
const SECRET_KEY_WORDS: &[&str] =
    &["password", "passwd", "passphrase", "secret", "token", "apikey", "api_key", "credential", "privatekey", "private_key", "key_pem", "keypem"];

/// The keys the dispatcher stamps or the caller authenticates with: never
/// part of the exact request, never replayed.
pub(crate) fn is_stamp_key(k: &str) -> bool {
    k == "token"
        || k.starts_with("principal")
        || k == crate::caller_workspace::PRINCIPAL_BOUND_KEY
        || k == crate::caller_workspace::CELL_SESSION_KEY
        || k == crate::caller_workspace::CLIENT_PROJECT_KEY
        || k == crate::workspace_sessions_routes::CALLER_KIND_KEY
}

pub(crate) fn key_is_secret(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    SECRET_KEY_WORDS.iter().any(|w| k.contains(w))
}

fn text_is_secret(s: &str) -> bool {
    !super::routes::is_content_hash(s.trim()) && super::routes::secret_shaped(s)
}

fn value_carries_secret(key: Option<&str>, v: &Value) -> bool {
    match v {
        Value::String(s) => (key.is_some_and(key_is_secret) && s.trim().chars().count() >= 6) || text_is_secret(s),
        Value::Array(a) => a.iter().any(|x| value_carries_secret(key, x)),
        Value::Object(m) => m.iter().any(|(k, x)| value_carries_secret(Some(k.as_str()), x)),
        _ => false,
    }
}

/// The request carries a secret: a secret-named key with a value, or a
/// secret-shaped value (the token prefixes and long-token shapes
/// `permission::routes::secret_shaped` checks). Such a request never goes
/// on a card.
pub(crate) fn carries_secret(params: &HashMap<String, String>, body: Option<&Value>) -> bool {
    params
        .iter()
        .filter(|(k, _)| !is_stamp_key(k))
        .any(|(k, v)| value_carries_secret(Some(k.as_str()), &Value::String(v.clone())))
        || body.is_some_and(|b| value_carries_secret(None, b))
}

/// The refusal for a request that carries a secret.
pub(crate) const SECRET_REASON: &str =
    "This request carries a secret, and a secret never goes on a card: keep it in the vault and name it instead.";

// ── the approver ────────────────────────────────────────────────────

/// The card's floor from the route's own login floor (`route_policy`): an
/// Owner route, a route no login may use and an unclassified one ask the
/// owner; every other route an Owner or Admin (never a Member: the generic
/// card is Admin tier).
pub(crate) fn approver_floor(path: &str, method: &str) -> Floor {
    use crate::routes::route_policy::Floor as R;
    let row = crate::routes::route_policy::lookup(path);
    let floor = row.and_then(|r| if method.eq_ignore_ascii_case("POST") { r.post.or(r.get) } else { r.get.or(r.post) });
    match floor {
        Some(R::Public | R::VoiceChat | R::Member | R::Admin) => Floor::Admin,
        Some(R::Owner | R::NoLogin) | None => Floor::Owner,
    }
}

// ── the fallthrough ─────────────────────────────────────────────────

/// What an unmapped 401/403 to an agent passport gets: a never row's
/// reason, the secret refusal, or the generic card's Ask line.
pub(crate) fn fallthrough(req: &Refused<'_>) -> Value {
    if let Some(n) = never_for(req) {
        return never_permission(n);
    }
    if carries_secret(req.params, req.body) {
        return not_a_card(SECRET_REASON.to_string());
    }
    if let Some(why) = super::request_refs::refusal(req.workspace_id, req.path, req.params, req.body) {
        return not_a_card(why);
    }
    // A preset with a secret not every workspace may use is an Owner's.
    let floor = if super::request_refs::needs_owner(req.path, req.body) { Floor::Owner } else { approver_floor(req.path, req.method) };
    match super::actions::request_once::keep(req, floor) {
        Ok(kept) => {
            let mut params = Map::new();
            params.insert("hash".into(), Value::String(kept.hash.clone()));
            params.insert("ref".into(), Value::String(kept.id.clone()));
            let action = super::actions::request_once::ACTION;
            let tail = super::walls::ask_tail(action, &params);
            serde_json::to_value(PermissionRefusal::requestable(action, params, floor.label(), tail)).expect("PermissionRefusal serializes")
        }
        // The request couldn't be kept (the card can't show all of it): it
        // can't be bound to a card, and the line says why.
        Err(why) => not_a_card(why),
    }
}

/// A refusal no card can ask for, with its reason as the line.
fn not_a_card(why: String) -> Value {
    let mut v = serde_json::to_value(PermissionRefusal::not_requestable("never a card")).expect("PermissionRefusal serializes");
    if let Value::Object(m) = &mut v {
        m.insert("hint".into(), Value::String(why));
        m.insert("never".into(), Value::Bool(true));
    }
    v
}

/// The agent's own `tickets ask` line for turning its Admin cards on, with
/// the exact request it wanted named.
fn admin_off_tail(req: &Refused<'_>) -> String {
    let handle = super::present::workspace_handle(req.workspace_id);
    let title = format!(
        "Please turn on Admin permission cards for {handle} ({} permission agent {handle} admin on), so I can ask to run {} {} once",
        cli_name!(),
        req.method.to_ascii_uppercase(),
        req.path
    );
    format!("tickets ask {}", super::walls::shell_word(&title))
}

/// Admin cards off for this agent (the tiers on, its general cards on):
/// a refusal that would have been a generic card says so and asks its
/// person to turn Admin cards on. `None` where the card tiers are off, the
/// general tier is off for the agent, a row or a machine hint maps the
/// refusal, or the never-list or a secret would refuse it anyway.
pub(crate) fn admin_off(req: &Refused<'_>, machine_hint: bool, mapped: bool) -> Option<Value> {
    if req.workspace_id.is_empty()
        || !matches!(req.status, 401 | 403)
        || mapped
        || machine_hint
        || !k2_core::permission::gate::server_on()
        || k2_core::permission::gate::agent_switch_on(req.workspace_id)
        || !k2_core::permission::gate::tiers_on()
        || !k2_core::permission::gate::general_enabled_for(req.workspace_id)
        || never_for(req).is_some()
        || carries_secret(req.params, req.body)
    {
        return None;
    }
    let tail = admin_off_tail(req);
    Some(json!({
        "adminCardsOff": true,
        "hint": "Your Admin permission cards are off, so this can't be a card yet: ask your person to turn them on.",
        "approvers": Floor::Admin.label(),
        "command": format!("{} {tail}", k2_core::agent_cli::name()),
        "tail": tail,
    }))
}

#[cfg(test)]
#[path = "generic_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "generic_verb_tests.rs"]
mod verb_tests;

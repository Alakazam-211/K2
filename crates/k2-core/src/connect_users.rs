//! Connect-user accounts + sessions for the PUBLIC K2 Connect tunnel
//! surface (K2SO #617).
//!
//! **Two auth levels.** The daemon owner holds the local daemon token
//! (`~/.k2/daemon.token`); that token is the OWNER credential — full
//! access including user management + tunnel control. A *connect-user*
//! is a username+password account the owner provisions; the remote
//! person logs in over `https://<sub>.k2.dev` and receives a session
//! token they then pass on every request. A connect-user gets general
//! daemon access but is NOT the owner (no user management, no tunnel
//! control). Granular per-user scopes are a FUTURE pass.
//!
//! **Storage.** Accounts live in `~/.k2/connect-users.json`, written
//! 0600 (owner-only) via tmp+rename — mirroring `tunnel/config.rs`. The
//! file holds argon2id password *hashes*, never plaintext. Sessions are
//! in-memory only (an `OnceLock<Mutex<HashMap>>` singleton like the
//! tunnel connector): a daemon restart simply forces a re-login, which
//! is fine for a session token.
//!
//! **Security posture.** This is the auth boundary for the public
//! tunnel. `verify` always runs an argon2 hash even for an unknown user
//! (constant-ish work) to blunt timing-based user enumeration. The
//! daemon route layer adds a fixed failure delay on top to slow
//! brute-force; richer rate-limiting is deferred.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::push::device_log::Reason as PushReason;
use crate::brand::PRODUCT_NAME;
use crate::cli_name;

/// Default session lifetime. A connect-user's session token is valid
/// for 7 days from issue (PRD connect-login-edge-only T1; was 30); after
/// that they re-login — the desktop client silently revives from its
/// keychain. Persisted records survive a daemon restart.
const SESSION_TTL_DAYS: i64 = 7;

/// Brute-force lockout policy (0.46.20, [`crate::signin_guard`]): this
/// many wrong passwords for one login from one device or network inside
/// 15 minutes lock that pair. The all-address and per-address limits are
/// in [`crate::signin_guard`].
pub const LOCKOUT_THRESHOLD: u32 = crate::signin_guard::PAIR_LIMIT as u32;

/// How long a first lock lasts (a repeat within a day doubles it).
pub const LOCKOUT_DURATION_MINUTES: i64 = crate::signin_guard::LOCK_SECS / 60;

/// Permission tier for a connect-user (K2SO #629). Strict hierarchy
/// `Owner > Admin > Member`. The local daemon-token holder (the host
/// machine's owner) is ALWAYS treated as `Owner` regardless of any stored
/// row — that authority lives in the token, not the file.
///
/// - **Owner**: add/remove/enable/disable ANY user + CHANGE ROLES + use
///   K2. Assignable to a connect-user.
/// - **Admin**: add/enable/disable users + use K2. CANNOT change roles;
///   CANNOT act on an Owner-role user.
/// - **Member**: connect + use K2 only. No user management. The DEFAULT
///   for existing rows (via `#[serde(default)]`) and newly added users.
///
/// **There is no Viewer.** The view-only tier was removed
/// (`prd-remove-viewer-role-v1.md`): anyone with a login is a trusted
/// operator, and limited access is what app passes (`k2skn_`) are for. A
/// stored `"viewer"` row loads as a DISABLED Member flagged `was_viewer`
/// (see [`ConnectUser`]'s deserializer and [`migrate_removed_viewers`]).
/// Every role parser refuses `"viewer"` with [`VIEWER_ROLE_REMOVED`].
///
/// **Voice & Chat only** (`voice_chat`, prd-voice-chat-only-members-v1,
/// 0.46.10) is the one narrow exception to "every login is a trusted
/// operator": a role BELOW Member that clears only the route table's
/// `VoiceChat` rows (voice rooms, its own account, and what the owner shares
/// with this login by id: agents' Threads, Gardens). Every Member row
/// refuses it (`route_policy::Floor::admits`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Lowest tier — listed first so the derived `Ord` ranks
    /// `VoiceChat < Member < Admin < Owner`. VARIANT ORDER IS LOAD-BEARING
    /// for `derive(Ord)`; the `role_ordering_*` test pins it.
    VoiceChat,
    /// The default: existing stored rows (pre-#629) and new users.
    #[default]
    Member,
    Admin,
    Owner,
}

/// The error every role parser gives for the retired `"viewer"` string
/// (`k2 users add --role viewer`, `POST /cli/users/set-role`, the boot
/// seed-users file). The CLI and Settings show it as-is.
pub const VIEWER_ROLE_REMOVED: &str = concat!("the viewer role was removed: a login is owner, admin or member, or Voice & Chat only (voice_chat) for someone who should only use voice rooms. For other limited access, give the person an app pass instead (", cli_name!(), " app).");

impl Role {
    /// Parse a wire role string (`"owner"` | `"admin"` | `"member"`).
    /// Case-insensitive; `None` for anything else, including the retired
    /// `"viewer"`. Use [`Role::parse_wire`] when the caller needs the error.
    pub fn from_wire(s: &str) -> Option<Role> {
        Role::parse_wire(s).ok()
    }

    /// [`Role::from_wire`] with a caller-facing error: `"viewer"` gets
    /// [`VIEWER_ROLE_REMOVED`]; anything else unknown gets
    /// `invalid role '<s>' (expected owner|admin|member|voice_chat)`.
    pub fn parse_wire(s: &str) -> Result<Role, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "owner" => Ok(Role::Owner),
            "admin" => Ok(Role::Admin),
            "member" => Ok(Role::Member),
            // `voice-chat` is the CLI spelling people type; the wire and
            // the store say `voice_chat`.
            "voice_chat" | "voice-chat" => Ok(Role::VoiceChat),
            "viewer" => Err(VIEWER_ROLE_REMOVED.to_string()),
            _ => Err(format!(
                "invalid role '{}' (expected owner|admin|member|voice_chat)",
                s.trim()
            )),
        }
    }

    /// The canonical wire string for this role (snake_case, matches serde).
    pub fn as_wire(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Member => "member",
            Role::VoiceChat => "voice_chat",
        }
    }

    /// The person-facing label ("Voice & Chat only" for `voice_chat`).
    pub fn label(self) -> &'static str {
        match self {
            Role::Owner => "Owner",
            Role::Admin => "Admin",
            Role::Member => "Member",
            Role::VoiceChat => "Voice & Chat only",
        }
    }
}

/// Whether `role` may manage users at all (add/remove/enable/disable).
/// True for `Admin` and `Owner`; false for `Member`.
pub fn can_manage_users(role: Role) -> bool {
    matches!(role, Role::Admin | Role::Owner)
}

/// Whether `role` may CHANGE other users' roles. Owner only.
pub fn can_change_roles(role: Role) -> bool {
    matches!(role, Role::Owner)
}

/// Whether an actor of `actor` role may perform a management action
/// (remove/disable/etc.) on a target of `target` role.
///
/// - `Owner` can act on anyone (Owner/Admin/Member).
/// - `Admin` can act on `Admin`/`Member` but NOT on an `Owner`.
/// - `Member` can act on no one.
pub fn can_act_on(actor: Role, target: Role) -> bool {
    match actor {
        Role::Owner => true,
        Role::Admin => target != Role::Owner,
        Role::Member | Role::VoiceChat => false,
    }
}

/// Whether an actor of `actor` role may change a login from `from` to `to`
/// (prd-voice-chat-only-members-v1 §5.3, Q1, V8). The Owner changes any
/// role. An Admin changes a Member or Voice & Chat only login to Member,
/// Voice & Chat only or Admin (0.47.0); never an Owner, never an existing
/// Admin or Owner.
pub fn can_set_role(actor: Role, from: Role, to: Role) -> bool {
    match actor {
        Role::Owner => true,
        // 0.47.0: an Admin adds or makes Admins too, from a
        // Member or Voice & Chat only login; never an Owner, and never a
        // change to an existing Admin or Owner.
        Role::Admin => {
            matches!(from, Role::Member | Role::VoiceChat) && matches!(to, Role::Member | Role::VoiceChat | Role::Admin)
        }
        Role::Member | Role::VoiceChat => false,
    }
}

/// What the owner shares with one Voice & Chat only login
/// (prd-voice-chat-only-members-v1, the reviewer extension): agents (by
/// workspace project id) whose Thread this login may read and post in, and
/// Gardens (by id) it may view read-only on a phone. Ids only: the daemon
/// resolves them to today's address and name on every read, so a renamed
/// agent or Garden keeps its share and a removed one drops out. They act
/// only while the login's role is `voice_chat` (a Member already reaches
/// everything a share names, through the Member routes).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Shares {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gardens: Vec<String>,
    /// Data sources (by name) whose card view this login may read on a
    /// shared Garden (security review M5): every other source, `member`
    /// viewers included, is closed to Voice & Chat only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// Shared agent id → the risks an owner or Admin accepted when they
    /// shared it anyway (`force`, re-review M2). Every shared post checks
    /// the agent again; a risk not on this list refuses the post.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub accepted_risks: std::collections::BTreeMap<String, Vec<String>>,
}

/// The most agents (and, separately, Gardens) one login may be shared.
pub const MAX_SHARES: usize = 16;

impl Shares {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.gardens.is_empty() && self.sources.is_empty()
    }

    /// Trimmed, sorted, deduplicated, blanks dropped; at most
    /// [`MAX_SHARES`] of each.
    pub fn normalized(mut self) -> Result<Shares, String> {
        for (what, list) in [("agents", &mut self.agents), ("gardens", &mut self.gardens), ("sources", &mut self.sources)] {
            let mut v: Vec<String> = list.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            v.sort();
            v.dedup();
            if v.len() > MAX_SHARES {
                return Err(format!("at most {MAX_SHARES} shared {what} per login"));
            }
            *list = v;
        }
        let agents = self.agents.clone();
        self.accepted_risks.retain(|id, risks| agents.contains(id) && !risks.is_empty());
        for risks in self.accepted_risks.values_mut() {
            risks.sort();
            risks.dedup();
        }
        Ok(self)
    }
}

/// On-disk role as it may appear in an OLD store: the retired `viewer`
/// still parses here so a pre-removal `connect-users.json` loads (and is
/// rewritten by [`migrate_removed_viewers`]) instead of failing the whole
/// file. Never serialized; never leaves this module.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum StoredRole {
    Viewer,
    VoiceChat,
    #[default]
    Member,
    Admin,
    Owner,
}

/// Deserialize-side twin of [`ConnectUser`]. Mirrors every field (same
/// serde defaults) plus the legacy [`StoredRole`]; `From` folds a stored
/// Viewer into a disabled Member flagged `was_viewer`.
#[derive(Deserialize)]
struct StoredConnectUser {
    username: String,
    password_hash: String,
    created_at: DateTime<Utc>,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    role: StoredRole,
    #[serde(default)]
    token_epoch: u64,
    #[serde(default)]
    must_change_password: bool,
    #[serde(default)]
    was_viewer: bool,
    #[serde(default = "default_can_clone")]
    can_clone: bool,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    first_name: Option<String>,
    #[serde(default)]
    last_name: Option<String>,
    #[serde(default)]
    id: String,
    #[serde(default)]
    shares: Shares,
    #[serde(default)]
    fixed_password: bool,
}

/// Clone permissions (prd-clone-carries-threads-and-vault-v1 D2):
/// "Can clone" defaults ON, so a row stored before 0.46.0 (no
/// field) keeps today's behaviour; the Owner turns it off per person.
fn default_can_clone() -> bool {
    true
}

impl From<StoredConnectUser> for ConnectUser {
    fn from(s: StoredConnectUser) -> Self {
        let legacy_viewer = s.role == StoredRole::Viewer;
        let role = match s.role {
            // Fail closed: a stored Viewer is NEVER loaded as an enabled
            // login. It becomes a disabled Member that the owner must
            // re-enable on purpose (nobody is silently upgraded).
            StoredRole::Viewer | StoredRole::Member => Role::Member,
            StoredRole::VoiceChat => Role::VoiceChat,
            StoredRole::Admin => Role::Admin,
            StoredRole::Owner => Role::Owner,
        };
        ConnectUser {
            id: s.id,
            username: s.username,
            password_hash: s.password_hash,
            created_at: s.created_at,
            disabled: s.disabled || legacy_viewer,
            role,
            token_epoch: s.token_epoch,
            must_change_password: s.must_change_password,
            was_viewer: s.was_viewer || legacy_viewer,
            legacy_viewer_unmigrated: legacy_viewer,
            can_clone: s.can_clone,
            color: s.color,
            first_name: s.first_name,
            last_name: s.last_name,
            shares: s.shares,
            fixed_password: s.fixed_password,
        }
    }
}

/// A provisioned connect-user account. Persisted to
/// `~/.k2/connect-users.json`. The `password_hash` is an argon2id
/// PHC string and is NEVER exposed off-disk (see [`ConnectUserView`]).
///
/// Deserializes through [`StoredConnectUser`] so a row stored with the
/// retired `"role":"viewer"` loads as a disabled Member with
/// `was_viewer` set, never as an enabled login.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "StoredConnectUser")]
pub struct ConnectUser {
    /// Stable, never-reused account id (uuid v4; Sew S28 rev 134 / K7).
    /// Connect users are otherwise keyed by username, which can be removed
    /// and added again; Sew needs an id that names one person forever
    /// (`k2:connect:<id>`). Minted on add, backfilled for older rows on the
    /// first store write (and at boot, [`backfill_user_ids`]); the id of a
    /// removed account goes on the store's `retired_ids` list so it is
    /// never handed out again. Empty only in memory for a row read from a
    /// file written before ids existed and not yet rewritten.
    #[serde(default)]
    pub id: String,
    /// Unique, lowercased, `^[a-z0-9_-]{2,}$`.
    pub username: String,
    /// argon2id PHC hash string. Secret — only ever lives on the 0600
    /// file and is the input to [`verify`].
    pub password_hash: String,
    /// RFC3339 creation timestamp.
    pub created_at: DateTime<Utc>,
    /// When true the account cannot authenticate (login fails) but the
    /// row is retained so the owner can re-enable it.
    #[serde(default)]
    pub disabled: bool,
    /// Permission tier (K2SO #629). `#[serde(default)]` → `Member` so
    /// pre-#629 stored rows (no `role` field) deserialize as Member.
    #[serde(default)]
    pub role: Role,
    /// Monotonic per-user session epoch (K2 Connect #4). A persisted
    /// session record stamps the user's epoch at issue; `validate_session`
    /// rejects any record whose stamped epoch != the user's CURRENT epoch.
    /// Bumping this in the five revoke sites (disable / remove / set-password
    /// / set-role / change-password) is the durable, restart-surviving
    /// "log out everywhere" — it invalidates every already-minted session
    /// for the user even across a daemon restart, without trusting any RAM
    /// map. `#[serde(default)]` → `0` so pre-#4 stored rows load unchanged.
    #[serde(default)]
    pub token_epoch: u64,
    /// K2 Cloud S1 (prd-k2-cloud-hosted-servers §6): when true the account
    /// must rotate its password before doing anything else. A session from
    /// this user still AUTHENTICATES but the route layer restricts it to
    /// whoami / change-password / logout until the flag clears. Set at
    /// provision: `users/add` and a password reset for someone else set
    /// it unless the caller sends `mustChangePassword: false` (0.46.8, a
    /// temporary password by default); the seed-users file opts in per
    /// row. Cleared by ANY
    /// successful password write ([`set_password`], which both the owner
    /// reset and self-service [`change_password`] route through).
    /// `#[serde(default)]` → `false` so pre-S1 stored rows load unchanged.
    #[serde(default)]
    pub must_change_password: bool,
    /// Viewer removal (`prd-remove-viewer-role-v1.md`): this account was a
    /// Viewer before the role was retired. It was disabled on the daemon
    /// update; Settings shows "was Viewer" with an "Enable as Member"
    /// action. Cleared when the account is enabled ([`set_disabled`]
    /// with `false`). Omitted on disk when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_viewer: bool,
    /// True only in memory, for a row that was read with the retired
    /// `"role":"viewer"` and not yet rewritten. [`migrate_removed_viewers`]
    /// persists the rewrite and writes the audit line. Never serialized.
    #[serde(skip)]
    pub legacy_viewer_unmigrated: bool,
    /// Settings → Admin Access → "Can clone" (prd-clone-carries-threads-
    /// and-vault-v1 §7.6, D2). Defaults ON (an absent field loads as
    /// `true`). Owner-role accounts are always allowed whatever this says;
    /// for Admin/Member logins the daemon's clone gate reads it on every
    /// clone door. Changed only by `POST /cli/users/set-can-clone` (Owner).
    #[serde(default = "default_can_clone")]
    pub can_clone: bool,
    /// The person colour this login chose (0.46.0): any `#rrggbb`
    /// ([`crate::person_color::normalize`]), or `None` for Automatic (the
    /// username hash). Set by `POST /cli/people/color`. Omitted on disk
    /// when unset, so older stores load unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Optional first / last name (0.46.0, [`crate::person_name`]): plain
    /// text, at most 64 characters each. Set by `POST /cli/people/name`
    /// or `POST /cli/users/add`. Omitted on disk when unset, so older
    /// stores load unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    /// Voice & Chat only shares ([`Shares`]). Omitted on disk when empty,
    /// so older stores load unchanged. Kept across a role change (they act
    /// only while the role is `voice_chat`).
    #[serde(default, skip_serializing_if = "Shares::is_empty")]
    pub shares: Shares,
    /// A fixed password (security review M3): the person can't change it and
    /// is never asked to (a shared review login, so one reviewer can't lock
    /// the next out). Only the owner or an Admin resets it. Omitted when
    /// false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_password: bool,
}

/// Redacted projection of a [`ConnectUser`] safe to return over the
/// wire — username + created_at + disabled, NEVER the hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectUserView {
    pub username: String,
    pub created_at: DateTime<Utc>,
    pub disabled: bool,
    /// Permission tier (K2SO #629). `#[serde(default)]` mirrors the stored
    /// row so a view round-trips even from a pre-#629 source.
    #[serde(default)]
    pub role: Role,
    /// Viewer removal: the account was a Viewer and was disabled on the
    /// daemon update. Settings offers "Enable as Member".
    #[serde(default)]
    pub was_viewer: bool,
    /// "Can clone" as stored (Owner-role rows are always allowed; the UI
    /// shows them on and locked). Absent on the wire from an older daemon
    /// → `true` (today's behaviour).
    #[serde(default = "default_can_clone")]
    pub can_clone: bool,
    /// The chosen person colour, or `None` (Automatic). Absent from an
    /// older daemon → `None`.
    #[serde(default)]
    pub color: Option<String>,
    /// Optional first / last name (0.46.0), `null` when unset. Absent
    /// from an older daemon → `None`.
    #[serde(default, rename = "firstName", alias = "first_name")]
    pub first_name: Option<String>,
    #[serde(default, rename = "lastName", alias = "last_name")]
    pub last_name: Option<String>,
    /// This login's `"First Last"` (either alone), else its username.
    /// Never empty from this daemon; `""` from an older one.
    #[serde(default, rename = "displayName", alias = "display_name")]
    pub display_name: String,
}

impl From<&ConnectUser> for ConnectUserView {
    fn from(u: &ConnectUser) -> Self {
        Self {
            username: u.username.clone(),
            created_at: u.created_at,
            disabled: u.disabled,
            role: u.role,
            was_viewer: u.was_viewer,
            can_clone: u.can_clone,
            color: u.color.clone(),
            first_name: u.first_name.clone(),
            last_name: u.last_name.clone(),
            display_name: crate::person_name::full_name(u.first_name.as_deref(), u.last_name.as_deref())
                .unwrap_or_else(|| u.username.clone()),
        }
    }
}

/// Agent-facing person row for `GET /cli/connections?users=1`.
/// Redacted to `{ username, role, disabled }` — never hash, createdAt, or
/// token_epoch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeopleRow {
    pub username: String,
    pub role: Role,
    pub disabled: bool,
}

// ─────────────────────────────────────────────────────────────────────
// Password policy (K2SO #620)
// ─────────────────────────────────────────────────────────────────────

/// Owner-configurable, server-enforced complexity policy for connect-user
/// passwords. Persisted alongside the user list in
/// `~/.k2/connect-users.json` under a top-level `policy` field. The
/// default preserves the pre-#620 behavior (length-8, no character-class
/// requirements) so existing stores load unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PasswordPolicy {
    /// Minimum password length. Clamped to a sane band on `set_policy`.
    pub min_length: usize,
    /// Require at least one non-alphanumeric character.
    pub require_special: bool,
    /// Require at least one ASCII digit.
    pub require_number: bool,
    /// Require at least one uppercase letter.
    pub require_uppercase: bool,
}

impl Default for PasswordPolicy {
    fn default() -> Self {
        Self {
            min_length: 8,
            require_special: false,
            require_number: false,
            require_uppercase: false,
        }
    }
}

/// Lower/upper bounds the policy's `min_length` is clamped to on save so a
/// misconfigured owner can't lock everyone out (too high) or disable the
/// length floor entirely (too low).
pub const POLICY_MIN_LENGTH_FLOOR: usize = 4;
pub const POLICY_MIN_LENGTH_CEIL: usize = 128;

/// Validate `pw` against `policy`, returning the FIRST unmet requirement as
/// a human-readable message. `Ok(())` means the password satisfies every
/// active rule. A "special" character is any non-alphanumeric character.
pub fn validate_password(pw: &str, policy: &PasswordPolicy) -> Result<(), String> {
    if pw.chars().count() < policy.min_length {
        return Err(format!(
            "Password must be at least {} characters.",
            policy.min_length
        ));
    }
    if policy.require_special && !pw.chars().any(|c| !c.is_alphanumeric()) {
        return Err("Password must include a special character.".to_string());
    }
    if policy.require_number && !pw.chars().any(|c| c.is_ascii_digit()) {
        return Err("Password must include a number.".to_string());
    }
    if policy.require_uppercase && !pw.chars().any(|c| c.is_uppercase()) {
        return Err("Password must include an uppercase letter.".to_string());
    }
    Ok(())
}

/// Read the stored password policy (default when the store/file is absent
/// or the field is missing).
pub fn get_policy() -> PasswordPolicy {
    load_store().map(|s| s.policy).unwrap_or_default()
}

/// Persist a new password policy, clamping `min_length` into
/// `[POLICY_MIN_LENGTH_FLOOR, POLICY_MIN_LENGTH_CEIL]`.
pub fn set_policy(mut policy: PasswordPolicy) -> Result<(), String> {
    policy.min_length = policy
        .min_length
        .clamp(POLICY_MIN_LENGTH_FLOOR, POLICY_MIN_LENGTH_CEIL);
    update_store(|store| {
        store.policy = policy;
        Ok(())
    })
}

// ─────────────────────────────────────────────────────────────────────
// Validation
// ─────────────────────────────────────────────────────────────────────

/// Normalize + validate a requested username. Lowercases, then enforces
/// `^[a-z0-9_-]{2,}$`. Returns the canonical (lowercased) form on
/// success, or an error string describing the rejection.
pub fn normalize_username(raw: &str) -> Result<String, String> {
    let lowered = raw.trim().to_ascii_lowercase();
    if lowered.len() < 2 {
        return Err("username must be at least 2 characters".to_string());
    }
    if !lowered
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(
            "username may contain only lowercase letters, digits, '_' and '-'".to_string(),
        );
    }
    Ok(lowered)
}

/// Names a Connect login can never have: the daemon uses them for callers
/// that aren't logins (`owner` is the owner token's session author and
/// person key, `agent` the author of a request with no person behind it).
/// A login with one of these names would read as that caller.
pub const RESERVED_USERNAMES: &[&str] = &["owner", "agent", crate::auth_audit::UNKNOWN_USERNAME];

/// Is `name` (any case, padded or not) a [`RESERVED_USERNAMES`] entry?
pub fn is_reserved_username(name: &str) -> bool {
    let n = name.trim();
    RESERVED_USERNAMES.iter().any(|r| r.eq_ignore_ascii_case(n))
}

/// The refusal for creating (or signing in as) a reserved name.
pub fn reserved_username_hint(name: &str) -> String {
    format!(
        "'{}' is a name {PRODUCT_NAME} uses for the server's owner and its agents, so no login can have it; pick another username",
        name.trim().to_ascii_lowercase()
    )
}

/// Existing logins whose names are reserved (made before 0.46.6). They
/// can't sign in and act as nobody until the owner removes them.
pub fn reserved_name_users() -> Result<Vec<String>, String> {
    Ok(list_users()?.into_iter().map(|u| u.username).filter(|u| is_reserved_username(u)).collect())
}

/// The doctor line for [`reserved_name_users`], or `None` when there are none.
pub fn reserved_name_doctor_line(users: &[String]) -> Option<String> {
    if users.is_empty() {
        return None;
    }
    Some(format!(
        "login(s) made before {PRODUCT_NAME} 0.46.6 with a name {PRODUCT_NAME} uses for the server's owner and its agents: {}. They can't sign in and have no access now. Remove each in Settings → Admin Access and add the person again under another username.",
        users.join(", ")
    ))
}

// ─────────────────────────────────────────────────────────────────────
// Hashing
// ─────────────────────────────────────────────────────────────────────

/// Hash a password with argon2id + a fresh per-user random salt.
pub(crate) fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("password hashing failed: {e}"))
}

thread_local! {
    /// argon2 verifies run on this thread (tests pin that every path of a
    /// password check pays for one, the unknown-name path included).
    static VERIFY_HASH_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many argon2 verifies this thread has run (see [`verify_hash`]).
pub fn verify_hash_calls_on_this_thread() -> u64 {
    VERIFY_HASH_CALLS.with(|c| c.get())
}

/// Verify a plaintext password against a stored argon2 PHC hash.
pub(crate) fn verify_hash(password: &str, hash: &str) -> bool {
    VERIFY_HASH_CALLS.with(|c| c.set(c.get() + 1));
    let parsed = match PasswordHash::new(hash) {
        Ok(h) => h,
        Err(_) => return false,
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

// ─────────────────────────────────────────────────────────────────────
// Persistence (mirrors tunnel/config.rs: $HOME-relative, 0600, tmp+rename)
// ─────────────────────────────────────────────────────────────────────

fn config_dir() -> PathBuf {
    crate::paths::k2_home()
}

/// Path to `~/.k2/connect-users.json`.
pub fn store_path() -> PathBuf {
    config_dir().join("connect-users.json")
}

#[cfg(unix)]
fn restrict_mode(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = fs::set_permissions(file, fs::Permissions::from_mode(0o600)) {
        crate::log_debug!("[connect_users] WARN chmod 0600 {}: {e}", file.display());
    }
}

/// Windows: an owner-only DACL, the 0600 of this OS.
#[cfg(not(unix))]
fn restrict_mode(file: &Path) {
    if let Err(e) = crate::private_fs::make_private_file(file) {
        crate::log_debug!("[connect_users] WARN make owner-only {}: {e}", file.display());
    }
}

/// On-disk shape: a flat list of accounts + the password policy.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    users: Vec<ConnectUser>,
    /// K2SO #620: owner-configurable password policy. `default` so existing
    /// files without the field still load (yielding the permissive default).
    #[serde(default)]
    policy: PasswordPolicy,
    /// Ids of removed accounts (K7). A new or backfilled id is never one
    /// of these, so a removed person's id never names someone else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retired_ids: Vec<String>,
    /// 0.46.18: the hosted first-owner claim was used (when, and by whom).
    /// Set once, never cleared: removing, demoting or disabling logins
    /// doesn't touch it, so the claim never opens a second time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_owner_claimed: Option<String>,
    /// 0.46.19: the claim was made but the hosted-claim marker is still on
    /// the server (when, and why it wasn't removed). Cleared once a later
    /// try removes it. A note only: the claim stays shut by
    /// `first_owner_claimed` whatever this says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_owner_marker_kept: Option<String>,
}

/// Whether the user store is on this server at all. A missing file
/// reads as an empty store everywhere else (a fresh box), so the claim
/// record reads as never made: callers that must fail closed on a removed
/// store (the report card's owner split) check this first. Only "not
/// found" is missing: a folder, link or anything else in its place is
/// present, and then fails to read (so it fails closed, never "no logins").
pub fn store_present() -> bool {
    !matches!(std::fs::symlink_metadata(store_path()), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// The hosted first-owner claim's record ([`Store::first_owner_claimed`]):
/// `Some` once a claim has been used on this server.
pub fn first_owner_claimed() -> Result<Option<String>, String> {
    Ok(load_store()?.first_owner_claimed)
}

/// Record that the hosted first-owner claim was used (`note`: when and
/// who). Refused when it already was; nothing ever clears it. Durable
/// before it returns: the file and its folder are fsynced, so a crash or
/// power loss right after the claim's answer can't undo the record.
pub fn record_first_owner_claimed(note: &str) -> Result<(), String> {
    update_store_with(true, |store| {
        if let Some(prev) = &store.first_owner_claimed {
            return Err(format!("the first-owner claim was already used ({prev})"));
        }
        store.first_owner_claimed = Some(note.to_string());
        Ok(())
    })
}

/// The "marker still there" note ([`Store::first_owner_marker_kept`]):
/// `Some` while a made claim's hosted-claim marker waits to be removed.
pub fn first_owner_marker_kept() -> Result<Option<String>, String> {
    Ok(load_store()?.first_owner_marker_kept)
}

/// Note that a made claim's marker is still on the server (`note`: when
/// and why). Durable like the claim's own record. A note already there is
/// kept (it says since when).
pub fn record_first_owner_marker_kept(note: &str) -> Result<(), String> {
    update_store_with(true, |store| {
        if store.first_owner_marker_kept.is_none() {
            store.first_owner_marker_kept = Some(note.to_string());
        }
        Ok(())
    })
}

/// The marker is gone: drop the note. `true` when there was one.
pub fn clear_first_owner_marker_kept() -> Result<bool, String> {
    if load_store()?.first_owner_marker_kept.is_none() {
        return Ok(false);
    }
    update_store_with(true, |store| Ok(store.first_owner_marker_kept.take().is_some()))
}

/// A fresh account id: uuid v4, not held by any account and never retired.
fn fresh_user_id(store: &Store) -> String {
    loop {
        let id = uuid::Uuid::new_v4().to_string();
        let taken = store.users.iter().any(|u| u.id == id) || store.retired_ids.iter().any(|r| r == &id);
        if !taken {
            return id;
        }
    }
}

/// Give every account without an id (rows from before K7) a fresh one, and
/// re-mint an id that two rows share (a hand-edited file). Returns how many
/// rows changed.
fn backfill_ids(store: &mut Store) -> usize {
    let mut changed = 0;
    for i in 0..store.users.len() {
        let id = store.users[i].id.clone();
        let dup = !id.is_empty() && store.users[..i].iter().any(|u| u.id == id);
        let retired = !id.is_empty() && store.retired_ids.iter().any(|r| r == &id);
        if id.is_empty() || dup || retired {
            let fresh = fresh_user_id(store);
            store.users[i].id = fresh;
            changed += 1;
        }
    }
    changed
}

/// Load the store. A missing/empty file yields an empty store; a
/// malformed file is an error (fail loud — never silently drop accounts
/// over a corrupt credential store).
fn load_store() -> Result<Store, String> {
    let file = store_path();
    if !file.exists() {
        return Ok(Store::default());
    }
    let raw = fs::read_to_string(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
    if raw.trim().is_empty() {
        return Ok(Store::default());
    }
    serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", file.display()))
}

/// Persist the store via tmp+rename then chmod 0600.
fn save_store(store: &Store) -> Result<(), String> {
    save_store_with(store, false)
}

/// [`save_store`]; `durable` also fsyncs the new file before the rename and
/// the folder after it (the first-owner claim's burn record).
fn save_store_with(store: &Store, durable: bool) -> Result<(), String> {
    let dir = config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let file = store_path();
    let tmp = dir.join(format!("connect-users.json.tmp.{}", std::process::id()));
    let body =
        serde_json::to_string_pretty(store).map_err(|e| format!("serialize store: {e}"))?;
    let written = if durable {
        (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut f = fs::File::create(&tmp)?;
            f.write_all(body.as_bytes())?;
            f.sync_all()
        })()
    } else {
        fs::write(&tmp, body.as_bytes())
    };
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    restrict_mode(&tmp);
    fs::rename(&tmp, &file).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", file.display())
    })?;
    restrict_mode(&file);
    if durable {
        sync_dir(&dir)?;
    }
    AUTH_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// Moves after every write of the login or session store in this process
/// (`prd-live-access-changes-v1` S1a). An open socket compares it before each
/// frame, so a kick or a removal stops that login's frames at once, and a
/// socket pays one atomic load while nothing moved. Not a proof of validity:
/// [`validate_session`] is the answer, and expiry or the other daemon's write
/// during a handoff doesn't move it, so sockets also re-validate on a tick.
static AUTH_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// See [`AUTH_GENERATION`].
pub fn auth_generation() -> u64 {
    AUTH_GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

/// Load-modify-save under a process lock so concurrent mutations don't
/// clobber each other.
fn store_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

fn update_store<R>(f: impl FnOnce(&mut Store) -> Result<R, String>) -> Result<R, String> {
    update_store_with(false, f)
}

/// [`update_store`]; `durable` fsyncs the write ([`save_store_with`]).
fn update_store_with<R>(durable: bool, f: impl FnOnce(&mut Store) -> Result<R, String>) -> Result<R, String> {
    let _g = store_lock();
    let mut store = load_store()?;
    // K7: every write also persists account ids for older rows.
    backfill_ids(&mut store);
    let r = f(&mut store)?;
    save_store_with(&store, durable)?;
    Ok(r)
}

/// fsync a folder, so a rename into it survives a crash.
#[cfg(unix)]
fn sync_dir(dir: &Path) -> Result<(), String> {
    fs::File::open(dir).and_then(|d| d.sync_all()).map_err(|e| format!("fsync {}: {e}", dir.display()))
}

/// Windows has no folder fsync through std (a folder can't be opened as a
/// file); the file itself was synced before the rename.
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// Boot step (K7): give every older account its stable id. Returns how
/// many rows got one (0 and no write on a normal boot).
pub fn backfill_user_ids() -> Result<usize, String> {
    let _g = store_lock();
    let mut store = load_store()?;
    let n = backfill_ids(&mut store);
    if n > 0 {
        save_store(&store)?;
    }
    Ok(n)
}

/// The stable id of `username` (K7), backfilling older rows first.
/// `Ok(None)` when there is no such account.
pub fn user_uuid(username: &str) -> Result<Option<String>, String> {
    let username = normalize_username(username)?;
    let _g = store_lock();
    let mut store = load_store()?;
    if backfill_ids(&mut store) > 0 {
        save_store(&store)?;
    }
    Ok(store.users.iter().find(|u| u.username == username).map(|u| u.id.clone()))
}

/// Sew S27 (`k2:connect:<id>` members): `(id, username, displayName)` of
/// every account that has an id, read-only (no backfill write; the daemon
/// backfills at boot). Disabled accounts included: a disabled login keeps
/// its member until its grant goes.
pub fn chat_member_facts() -> Result<Vec<(String, String, String)>, String> {
    let store = load_store()?;
    Ok(store
        .users
        .iter()
        .filter(|u| !u.id.is_empty())
        .map(|u| (u.id.clone(), u.username.clone(), ConnectUserView::from(u).display_name))
        .collect())
}

/// The K2 Admin Space's view of every Connect login with an id (voice
/// rooms, prd-k2-voice-rooms-v1 §2.3): `(id, username, role, disabled)`.
pub fn admin_space_facts() -> Result<Vec<(String, String, Role, bool)>, String> {
    let store = load_store()?;
    Ok(store
        .users
        .iter()
        .filter(|u| !u.id.is_empty())
        .map(|u| (u.id.clone(), u.username.clone(), u.role, u.disabled))
        .collect())
}

// ─────────────────────────────────────────────────────────────────────
// Account management (owner-only at the route layer)
// ─────────────────────────────────────────────────────────────────────

/// List all accounts as redacted views (no hashes). Sorted by username.
pub fn list_users() -> Result<Vec<ConnectUserView>, String> {
    let store = load_store()?;
    let mut views: Vec<ConnectUserView> = store.users.iter().map(ConnectUserView::from).collect();
    views.sort_by(|a, b| a.username.cmp(&b.username));
    Ok(views)
}

/// Humans on this box for agents: synthesized host owner + every stored
/// connect-user (owner/admin/member, including disabled).
///
/// `owner_display` is the same string as human `[from …]`
/// (`resolve_owner_from` / `owner_from_or_default`). Empty/blank falls
/// back to `"owner"`. Dedup is case-insensitive against that display
/// name: a matching connect-user keeps its **stored** role/disabled
/// (not forced to owner).
pub fn list_people_for_agents(owner_display: &str) -> Result<Vec<PeopleRow>, String> {
    let owner = owner_display.trim();
    let owner_username = if owner.is_empty() { "owner" } else { owner };
    let users = list_users()?;
    let owner_matched = users
        .iter()
        .any(|u| u.username.eq_ignore_ascii_case(owner_username));
    let mut rows = Vec::with_capacity(users.len() + usize::from(!owner_matched));
    if !owner_matched {
        rows.push(PeopleRow {
            username: owner_username.to_string(),
            role: Role::Owner,
            disabled: false,
        });
    }
    for u in users {
        // prd-voice-chat-only-members-v1 §6.4 (Q5): a Voice & Chat only
        // person is not someone an agent works with on this box.
        if u.role == Role::VoiceChat {
            continue;
        }
        rows.push(PeopleRow {
            username: u.username,
            role: u.role,
            disabled: u.disabled,
        });
    }
    Ok(rows)
}

/// Whether `username` is a Voice & Chat only login right now (agents may
/// not assign it tickets or message it, §6.4). `false` for an unknown name.
pub fn is_voice_chat_only(username: &str) -> bool {
    role_for_user(username) == Some(Role::VoiceChat)
}

/// Provision a new account. Validates + lowercases the username, rejects
/// duplicates, hashes the password with a fresh salt.
pub fn add_user(username: &str, password: &str) -> Result<(), String> {
    add_user_with_names(username, password, None, None)
}

/// [`add_user`] with optional first / last names (0.46.0). Both are
/// normalized ([`crate::person_name::normalize`]) BEFORE anything is
/// written, so a bad name creates no user.
pub fn add_user_with_names(
    username: &str,
    password: &str,
    first_name: Option<&str>,
    last_name: Option<&str>,
) -> Result<(), String> {
    add_user_inner(username, password, first_name, last_name, false, &NewLogin::default())
}

/// What a new login starts as, written in the SAME store write that makes
/// the account (prd-voice-chat-only-members-v1 V5): a Voice & Chat only
/// login is never a Member, not even between two writes.
#[derive(Debug, Clone, Default)]
pub struct NewLogin {
    /// `None` = Member.
    pub role: Option<Role>,
    pub must_change_password: bool,
    pub shares: Shares,
    /// See [`ConnectUser::fixed_password`]; forces `must_change_password`
    /// off.
    pub fixed_password: bool,
}

/// [`add_user_with_names`] made at its role, temporary-password flag and
/// shares in one write. Shares are only for `voice_chat` (an error for any
/// other role).
pub fn add_user_with_role(
    username: &str,
    password: &str,
    first_name: Option<&str>,
    last_name: Option<&str>,
    new: &NewLogin,
) -> Result<(), String> {
    add_user_inner(username, password, first_name, last_name, false, new)
}

/// Tests only: a login with a reserved name, as one made before 0.46.6
/// (when nothing refused it) would be stored.
#[cfg(any(test, feature = "test-util"))]
pub fn test_add_legacy_reserved_user(username: &str, password: &str) -> Result<(), String> {
    add_user_inner(username, password, None, None, true, &NewLogin::default())
}

/// A new login's fields after every check that needs no store read.
struct PreparedLogin {
    username: String,
    role: Role,
    shares: Shares,
    first_name: Option<String>,
    last_name: Option<String>,
}

/// The checks of a new login that need no store read: the username, its
/// role and shares, the names, a non-empty password.
fn prepare_new_login(
    username: &str,
    password: &str,
    first_name: Option<&str>,
    last_name: Option<&str>,
    allow_reserved: bool,
    new: &NewLogin,
) -> Result<PreparedLogin, String> {
    let username = normalize_username(username)?;
    let role = new.role.unwrap_or(Role::Member);
    let shares = new.shares.clone().normalized()?;
    if role != Role::VoiceChat && !shares.is_empty() {
        return Err("shares are only for a Voice & Chat only (voice_chat) login".to_string());
    }
    if is_reserved_username(&username) && !allow_reserved {
        return Err(reserved_username_hint(&username));
    }
    let first_name = match first_name {
        Some(raw) => crate::person_name::normalize(raw).map_err(|e| format!("firstName: {e}"))?,
        None => None,
    };
    let last_name = match last_name {
        Some(raw) => crate::person_name::normalize(raw).map_err(|e| format!("lastName: {e}"))?,
        None => None,
    };
    if password.is_empty() {
        return Err("password must not be empty".to_string());
    }
    Ok(PreparedLogin { username, role, shares, first_name, last_name })
}

/// The store's refusals of a new login: the password rules and a name
/// already taken. Read inside the add's own write too.
fn store_refuses_new_login(store: &Store, username: &str, password: &str) -> Result<(), String> {
    // Enforce the stored password policy (K2SO #620).
    validate_password(password, &store.policy)?;
    if store.users.iter().any(|u| u.username == username) {
        return Err(format!("user '{username}' already exists"));
    }
    Ok(())
}

/// Every refusal [`add_user_with_role`] would give, with nothing written
/// (0.46.20): the username, the names, the role and shares, the password
/// rules and a name already taken. A caller whose own check asks a person
/// (this computer's user check) runs this first, so nobody is asked for an
/// add that would be refused anyway. The add checks all of it again inside
/// its one write.
pub fn check_new_login(
    username: &str,
    password: &str,
    first_name: Option<&str>,
    last_name: Option<&str>,
    new: &NewLogin,
) -> Result<(), String> {
    let p = prepare_new_login(username, password, first_name, last_name, false, new)?;
    store_refuses_new_login(&load_store()?, &p.username, password)
}

fn add_user_inner(
    username: &str,
    password: &str,
    first_name: Option<&str>,
    last_name: Option<&str>,
    allow_reserved: bool,
    new: &NewLogin,
) -> Result<(), String> {
    let PreparedLogin { username, role, shares, first_name, last_name } =
        prepare_new_login(username, password, first_name, last_name, allow_reserved, new)?;
    let hash = hash_password(password)?;
    let seen = username.clone();
    update_store(|store| {
        store_refuses_new_login(store, &username, password)?;
        let id = fresh_user_id(store);
        store.users.push(ConnectUser {
            id,
            username,
            password_hash: hash,
            created_at: Utc::now(),
            disabled: false,
            // New users default to Member (K2SO #629); an Owner promotes
            // via set_role. A Voice & Chat only login is made at that role
            // here, never a Member first (V5).
            role,
            // Fresh users start at epoch 0 (K2 Connect #4). The first
            // revoke event bumps it to 1.
            token_epoch: 0,
            // K2 Cloud S1: `users/add` (temporary by default since
            // 0.46.8) and the seed-users file pass it in `new`. A fixed
            // password is never temporary.
            must_change_password: new.must_change_password && !new.fixed_password,
            was_viewer: false,
            legacy_viewer_unmigrated: false,
            // D2: "Can clone" starts ON; the Owner narrows per person.
            can_clone: true,
            color: None,
            first_name,
            last_name,
            shares,
            fixed_password: new.fixed_password,
        });
        Ok(())
    })?;
    // Sew S27: a login listed in `ownerAccounts` only counts once it
    // exists, so adding one can change the `k2:owner` chat username.
    crate::tool_hook::kick_reconcile();
    // thread-read-v1: a new teammate starts with everything read, not with
    // the server's whole history unread.
    if let Some(db) = crate::db::try_shared() {
        let conn = db.lock();
        if crate::read_state::tables_exist(&conn) {
            if let Err(e) = crate::read_state::ensure_person(&conn, &seen.to_ascii_lowercase()) {
                crate::log_debug!("[connect_users] read state for '{seen}' not seeded: {e}");
            }
        }
    }
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
    Ok(())
}

/// The refusal code when a change would leave the server with no active
/// Owner login ([`would_leave_no_owner`]). The routes answer it as
/// `409 {"error":"last_owner","message":LAST_OWNER_HINT}`.
pub const LAST_OWNER: &str = "last_owner";

/// What a person reads with [`LAST_OWNER`].
pub const LAST_OWNER_HINT: &str = "This is the server's last Owner. Make someone else an Owner first.";

/// The `Err` text of a [`LAST_OWNER`] refusal from the store writes below.
fn last_owner_err() -> String {
    format!("{LAST_OWNER}: {LAST_OWNER_HINT}")
}

/// Whether an `Err` from [`remove_user_keeping_an_owner`],
/// [`set_disabled_keeping_an_owner`] or [`set_role_checked`] is the
/// last-Owner refusal.
pub fn is_last_owner_err(e: &str) -> bool {
    e.starts_with(LAST_OWNER) && e[LAST_OWNER.len()..].starts_with(':')
}

/// The last-Owner rule: true when `username` is an enabled Owner login and
/// no OTHER Owner login is active (enabled and not locked out), so removing,
/// demoting or disabling it would leave nobody who can sign in as an Owner.
/// Read inside the store write, under the store lock, so two concurrent
/// changes can't both see the other Owner and both pass. The owner token
/// never counts: it is this machine's credential, not a person, and on a
/// hosted server nobody may hold it.
fn would_leave_no_owner(store: &Store, username: &str) -> bool {
    let Some(target) = store.users.iter().find(|u| u.username == username) else {
        return false;
    };
    if target.role != Role::Owner || target.disabled {
        return false;
    }
    !store
        .users
        .iter()
        .any(|u| u.username != username && u.role == Role::Owner && !u.disabled && !is_locked(&u.username))
}

/// Remove an account and revoke any live sessions for it. No last-Owner
/// rule: the routes use [`remove_user_keeping_an_owner`]; this one is for
/// taking back a login this server just made (the first-owner claim's
/// undo) and for tests.
pub fn remove_user(username: &str) -> Result<(), String> {
    remove_user_with(username, false)
}

/// [`remove_user`], refused with [`LAST_OWNER`] when `username` is the last
/// active Owner login (`POST /cli/users/remove`).
pub fn remove_user_keeping_an_owner(username: &str) -> Result<(), String> {
    remove_user_with(username, true)
}

fn remove_user_with(username: &str, keep_an_owner: bool) -> Result<(), String> {
    let username = normalize_username(username)?;
    let mut gone_id = String::new();
    update_store(|store| {
        let Some(pos) = store.users.iter().position(|u| u.username == username) else {
            return Err(format!("user '{username}' not found"));
        };
        if keep_an_owner && would_leave_no_owner(store, &username) {
            return Err(last_owner_err());
        }
        let gone = store.users.remove(pos);
        gone_id = gone.id.clone();
        // K7: the removed person's id is never handed out again.
        if !gone.id.is_empty() && !store.retired_ids.contains(&gone.id) {
            store.retired_ids.push(gone.id);
        }
        Ok(())
    })?;
    revoke_user_sessions_of(&username, Some(gone_id.clone()).filter(|i| !i.is_empty()), EndReason::Removed);
    // 0.46.20 (S5): the removed login's lockout counts and known-device
    // passes go with it.
    if let Err(e) = clear_lockout(&username) {
        crate::log_debug!("[connect_users] sign-in lockout cleanup for '{username}' failed: {e}");
    }
    // Sew S27: the login's chat grant goes, which deprovisions its
    // `k2:connect:<id>` member (as a removed App user's does).
    if !gone_id.is_empty() {
        if let Err(e) = crate::tool_hook::connect_user_removed(&gone_id) {
            crate::log_debug!("[connect_users] chat grant cleanup for '{username}' failed: {e}");
        }
    }
    // TP11 (prd-thread-push-notifications-v1): a removed login's phones
    // stop getting pushes and its notification rows go with it.
    if let Some(db) = crate::db::try_shared() {
        if let Err(e) = crate::notify_prefs::cleanup_removed_user(&db.lock(), &username) {
            crate::log_debug!("[connect_users] notify cleanup for '{username}' failed: {e}");
        }
        // 0.46.8: the login's profile picture goes with it.
        if let Err(e) = crate::person_picture::remove_for_user_id(&db.lock(), &gone_id) {
            crate::log_debug!("[connect_users] picture cleanup for '{username}' failed: {e}");
        }
    }
    // Sew S27: removing the owner's linked login changes the `k2:owner`
    // chat username (next linked login, else `owner`).
    crate::tool_hook::kick_reconcile();
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
    Ok(())
}

/// Reset an account's password (re-hashes) and revoke its live sessions
/// so the old session token can't be replayed after a rotation.
pub fn set_password(username: &str, password: &str) -> Result<(), String> {
    let username = normalize_username(username)?;
    if password.is_empty() {
        return Err("password must not be empty".to_string());
    }
    let hash = hash_password(password)?;
    update_store(|store| {
        // Enforce the stored password policy (K2SO #620).
        validate_password(password, &store.policy)?;
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        user.password_hash = hash;
        // K2 Connect #4: bump the durable epoch so every already-minted
        // session is invalidated even across a restart, not just dropped
        // from the (best-effort) persistent record set below.
        user.token_epoch = user.token_epoch.wrapping_add(1);
        // K2 Cloud S1: ANY successful password write satisfies a pending
        // forced rotation. Both the owner reset (this route) and the
        // self-service change_password (which calls set_password) clear it.
        user.must_change_password = false;
        Ok(())
    })?;
    revoke_user_sessions_because(&username, EndReason::PasswordChanged);
    // K2SO #620: an owner reset must immediately UNLOCK a stuck user —
    // clear any lockout (failed_count/locked_until) so a correct login
    // succeeds right away. (change_password already clears on success via
    // check_and_record; this is specifically the owner-reset path.)
    // The bool and a store error are ignored here; the unlock route reports them.
    let _ = clear_lockout(&username);
    Ok(())
}

/// A password reset someone else vouches for (0.46.20): the root owner
/// reset (`temporary`: the person chooses their own at the next sign-in;
/// a fixed password stops being fixed) and a reset link (the person chose
/// it, so it is kept). `role_ok(role, disabled)` is checked against the
/// login's stored role and whether it is turned off, inside the same store write as the new hash, so a role change in
/// between can't slip past it (`Err(refused)` when it fails). Checks the
/// password policy, bumps the token epoch (every session and paired phone
/// minted before is dead), clears a lockout, and ends the login's live
/// and device sessions. `Ok`: how many sessions it ended.
pub fn reset_password_vouched(
    username: &str,
    password: &str,
    temporary: bool,
    role_ok: impl FnOnce(Role, bool) -> bool,
    refused: &str,
) -> Result<usize, String> {
    let username = normalize_username(username)?;
    if password.is_empty() {
        return Err("password must not be empty".to_string());
    }
    let hash = hash_password(password)?;
    update_store(|store| {
        validate_password(password, &store.policy)?;
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        if !role_ok(user.role, user.disabled) {
            return Err(refused.to_string());
        }
        user.password_hash = hash;
        user.token_epoch = user.token_epoch.wrapping_add(1);
        user.must_change_password = temporary;
        if temporary {
            user.fixed_password = false;
        }
        Ok(())
    })?;
    let ended = revoke_user_sessions_because(&username, EndReason::PasswordChanged) + revoke_user_device_sessions_because(&username, EndReason::PasswordChanged);
    let _ = clear_lockout(&username);
    Ok(ended)
}

/// Enable/disable an account. Disabling revokes live sessions so a
/// disabled user is immediately locked out, not just blocked at next
/// login. No last-Owner rule (tests and internal setup); the route uses
/// [`set_disabled_keeping_an_owner`].
pub fn set_disabled(username: &str, disabled: bool) -> Result<(), String> {
    set_disabled_with(username, disabled, false)
}

/// [`set_disabled`], refused with [`LAST_OWNER`] when it would turn off the
/// last active Owner login (`POST /cli/users/set-disabled`). Turning
/// sign-in on is never refused.
pub fn set_disabled_keeping_an_owner(username: &str, disabled: bool) -> Result<(), String> {
    set_disabled_with(username, disabled, true)
}

fn set_disabled_with(username: &str, disabled: bool, keep_an_owner: bool) -> Result<(), String> {
    let username = normalize_username(username)?;
    update_store(|store| {
        if keep_an_owner && disabled && would_leave_no_owner(store, &username) {
            return Err(last_owner_err());
        }
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        user.disabled = disabled;
        // Viewer removal: enabling a former Viewer is the owner's explicit
        // "Enable as Member" — the account is a plain Member from here on.
        if !disabled {
            user.was_viewer = false;
        }
        // K2 Connect #4: bump the durable epoch ONLY when disabling so an
        // already-minted session is invalidated across a restart. (Even if
        // the epoch matched, `validate_session` also re-asserts `!disabled`,
        // so disabling is doubly covered; bumping keeps the semantics —
        // disable is a revoke — explicit.)
        if disabled {
            user.token_epoch = user.token_epoch.wrapping_add(1);
        }
        Ok(())
    })?;
    if disabled {
        revoke_user_sessions_because(&username, EndReason::Disabled);
    }
    // Voice rooms: a disabled login leaves the K2 Admin Space; enabled, it
    // comes back.
    if crate::voice_preview::enabled() {
        crate::tool_hook::kick_reconcile();
    }
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
    Ok(())
}

/// Settings → Admin Access → "Can clone" (prd-clone-carries-threads-and-
/// vault-v1 §7.6). Authorization (Owner only) is the route's job; this is
/// the raw store mutation. No session revoke: the clone gate reads the
/// flag on every request, so a change applies to the next clone call.
/// Errors when the user doesn't exist.
pub fn set_can_clone(username: &str, can_clone: bool) -> Result<(), String> {
    let username = normalize_username(username)?;
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        user.can_clone = can_clone;
        Ok(())
    })
}

/// Set (or clear, with `None`) a login's chosen person colour (0.46.0).
/// The value must be a `#RRGGBB` ([`crate::person_color::normalize`]);
/// it is stored lowercase. Authorization is the route's job. No session revoke: a
/// colour is cosmetic. Errors when the user doesn't exist.
pub fn set_color(username: &str, color: Option<&str>) -> Result<(), String> {
    let username = normalize_username(username)?;
    let color = match color {
        Some(raw) => Some(crate::person_color::normalize(raw)?),
        None => None,
    };
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        user.color = color;
        Ok(())
    })
}

/// Set a login's first and/or last name (0.46.0). For each part: `None`
/// leaves it unchanged; `Some("")` (or whitespace) clears it; anything
/// else is normalized by [`crate::person_name::normalize`] (plain text,
/// at most 64 characters). Both are validated before either is written.
/// Authorization is the route's job; no session revoke (cosmetic).
/// Errors when the user doesn't exist.
pub fn set_names(username: &str, first: Option<&str>, last: Option<&str>) -> Result<(), String> {
    let username = normalize_username(username)?;
    let first = match first {
        Some(raw) => Some(crate::person_name::normalize(raw).map_err(|e| format!("firstName: {e}"))?),
        None => None,
    };
    let last = match last {
        Some(raw) => Some(crate::person_name::normalize(raw).map_err(|e| format!("lastName: {e}"))?),
        None => None,
    };
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        if let Some(f) = first {
            user.first_name = f;
        }
        if let Some(l) = last {
            user.last_name = l;
        }
        Ok(())
    })?;
    // Sew S27: the owner's linked account's names are the `k2:owner`
    // chat profile's display name.
    crate::tool_hook::kick_reconcile();
    // The agents' User roster shows real names beside usernames.
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
    Ok(())
}

/// What the login store says one login may do. The daemon compares it to
/// tell that login's open sockets their access changed
/// (`login_access_live`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRights {
    /// The stable id (K7): its `connect` chat grant is keyed by it. Empty for
    /// a row not yet backfilled.
    pub id: String,
    pub role: Role,
    pub can_clone: bool,
    pub shares: Shares,
    pub must_change_password: bool,
}

/// [`LoginRights`] of `username`, from one read of the store. `Ok(None)` for
/// an account that is gone or disabled (it can't sign in, so it holds no
/// access to compare).
pub fn login_rights(username: &str) -> Result<Option<LoginRights>, String> {
    let username = normalize_username(username)?;
    let store = load_store()?;
    Ok(store.users.iter().find(|u| u.username == username && !u.disabled).map(|u| LoginRights {
        id: u.id.clone(),
        role: u.role,
        can_clone: u.can_clone,
        shares: u.shares.clone(),
        must_change_password: u.must_change_password,
    }))
}

/// Whether `username` may use the clone doors on this server: Owner-role
/// accounts always; Admin/Member when their "Can clone" is on. Unknown
/// users, disabled accounts and an unreadable store → `false` (fail
/// closed).
pub fn can_clone(username: &str) -> bool {
    let Ok(normalized) = normalize_username(username) else {
        return false;
    };
    let Ok(store) = load_store() else {
        return false;
    };
    store
        .users
        .iter()
        .find(|u| u.username == normalized)
        .is_some_and(|u| !u.disabled && u.role != Role::VoiceChat && (u.role == Role::Owner || u.can_clone))
}

/// Set a user's permission role (K2SO #629). Authorization (only an
/// Owner may change roles) is enforced at the route layer; this is the
/// raw store mutation. Revokes the user's live sessions so the new role
/// takes effect immediately (forced re-login) rather than lingering for
/// up to the token TTL on already-issued sessions. Errors when the user
/// doesn't exist.
pub fn set_role(username: &str, role: Role) -> Result<(), String> {
    set_role_from(username, role).map(|_| ())
}

/// [`set_role`], returning the role the login had before (for the audit
/// line, `prd-voice-chat-only-members-v1` V7).
///
/// **Live for Voice & Chat only (§7, Q2):** a change INTO or OUT OF
/// `voice_chat` doesn't bump the epoch or revoke sessions. The route gate
/// reads the role on every request and every socket re-checks its floor
/// when the store moves ([`auth_generation`]), so the change acts at once
/// without a sign-out. Any other change keeps today's forced re-login. A
/// change INTO `voice_chat` ends the login's paired phones (Q3).
pub fn set_role_from(username: &str, role: Role) -> Result<Role, String> {
    let username = normalize_username(username)?;
    let before = update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        let before = user.role;
        user.role = role;
        if !role_change_is_live(before, role) {
            // K2 Connect #4: bump the durable epoch so a session minted
            // under the OLD role can't keep that baked-in role across a
            // restart.
            user.token_epoch = user.token_epoch.wrapping_add(1);
        }
        Ok(before)
    })?;
    if !role_change_is_live(before, role) {
        revoke_user_sessions_because(&username, EndReason::RoleChanged);
    } else if role == Role::VoiceChat && before != Role::VoiceChat {
        let ended = revoke_user_device_sessions_because(&username, EndReason::RoleChanged);
        if ended > 0 {
            crate::log_debug!("[connect_users] {username} is Voice & Chat only: {ended} paired phone(s) ended");
        }
        logins_ended(&user_session_digests(&username), Some(ended_person(&username, None)));
    }
    // Voice rooms (V13): a role change is a level sync in the K2 Admin
    // Space (Owner/Admin → moderator, Member → member). The sweep plans it.
    if crate::voice_preview::enabled() {
        crate::tool_hook::kick_reconcile();
    }
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
    Ok(before)
}

/// [`set_role_from`] with the actor's permission ([`can_set_role`]) checked
/// against the role read INSIDE the same store write (security review L9):
/// a concurrent change can't slip a role past the rule. `Err` text starts
/// `role_change_not_allowed` when the rule refuses, and is [`LAST_OWNER`]
/// ([`is_last_owner_err`]) when it would demote the last active Owner
/// login, checked in the same write.
pub fn set_role_checked(actor: Role, username: &str, role: Role) -> Result<Role, String> {
    let username = normalize_username(username)?;
    let before = update_store(|store| {
        let last_owner = role != Role::Owner && would_leave_no_owner(store, &username);
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        let before = user.role;
        if !can_set_role(actor, before, role) {
            return Err("role_change_not_allowed: an Admin moves people only between Member and Voice & Chat only".to_string());
        }
        if last_owner {
            return Err(last_owner_err());
        }
        user.role = role;
        if !role_change_is_live(before, role) {
            user.token_epoch = user.token_epoch.wrapping_add(1);
        }
        Ok(before)
    })?;
    after_role_change(&username, before, role);
    Ok(before)
}

fn after_role_change(username: &str, before: Role, role: Role) {
    if !role_change_is_live(before, role) {
        revoke_user_sessions_because(username, EndReason::RoleChanged);
    } else if role == Role::VoiceChat && before != Role::VoiceChat {
        let ended = revoke_user_device_sessions_because(username, EndReason::RoleChanged);
        if ended > 0 {
            crate::log_debug!("[connect_users] {username} is Voice & Chat only: {ended} paired phone(s) ended");
        }
        logins_ended(&user_session_digests(username), Some(ended_person(username, None)));
    }
    if crate::voice_preview::enabled() {
        crate::tool_hook::kick_reconcile();
    }
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
}

/// A role change that applies live, with no sign-out: into or out of
/// Voice & Chat only (or no change at all).
pub fn role_change_is_live(from: Role, to: Role) -> bool {
    from == to || from == Role::VoiceChat || to == Role::VoiceChat
}

/// Replace a Voice & Chat only login's shares. Errors for an unknown user
/// and for any other role (`not_voice_chat`). The store write moves
/// [`auth_generation`], so open sockets re-check at once.
pub fn set_shares(username: &str, shares: Shares) -> Result<Shares, String> {
    let username = normalize_username(username)?;
    let shares = shares.normalized()?;
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        if user.role != Role::VoiceChat {
            return Err(format!("not_voice_chat: '{username}' is {}; shares are only for a Voice & Chat only login", user.role.as_wire()));
        }
        user.shares = shares.clone();
        Ok(shares)
    })
}

/// The shares of a live (not disabled) Voice & Chat only login. `None` for
/// any other role, an unknown or disabled login, or an unreadable store
/// (fail closed: nothing is shared).
pub fn voice_chat_shares(username: &str) -> Option<Shares> {
    let normalized = normalize_username(username).ok()?;
    let store = load_store().ok()?;
    store
        .users
        .iter()
        .find(|u| u.username == normalized && !u.disabled && u.role == Role::VoiceChat)
        .map(|u| u.shares.clone())
}

/// The stored shares of every login, by username (`GET /cli/users`).
pub fn shares_by_user() -> Result<HashMap<String, Shares>, String> {
    let store = load_store()?;
    Ok(store.users.iter().map(|u| (u.username.clone(), u.shares.clone())).collect())
}

/// A login's second step changed (an authenticator set up or replaced,
/// 0.47.2 M1): bump its durable token epoch and end its sessions, as a
/// password change does. Every session and paired phone minted before is
/// dead, and so is a second-step token stamped with the old epoch.
/// Returns how many sessions were ended.
pub fn end_sessions_for_factor_change(username: &str) -> Result<usize, String> {
    let username = normalize_username(username)?;
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        user.token_epoch = user.token_epoch.wrapping_add(1);
        Ok(())
    })?;
    Ok(revoke_user_sessions(&username))
}

/// End every paired phone (device session) of `username`; password
/// sessions stay. Returns how many ended.
pub fn revoke_user_device_sessions(username: &str) -> usize {
    revoke_user_device_sessions_because(username, EndReason::Revoked)
}

/// [`revoke_user_device_sessions`] that records `reason` as why they ended.
pub fn revoke_user_device_sessions_because(username: &str, reason: EndReason) -> usize {
    let Ok(username) = normalize_username(username) else { return 0 };
    let ids: Vec<String> = match device_sessions(Some(&username)) {
        Ok(v) => v.into_iter().map(|d| d.id).collect(),
        Err(e) => {
            crate::log_debug!("[connect_users] device sessions of {username}: {e}");
            return 0;
        }
    };
    let mut n = 0;
    for id in ids {
        match revoke_device_session_because(&id, Some(&username), reason) {
            Ok(Some(_)) => n += 1,
            Ok(None) => {}
            Err(e) => crate::log_debug!("[connect_users] end device {id} of {username}: {e}"),
        }
    }
    n
}

/// Viewer removal boot migration (`prd-remove-viewer-role-v1.md` RV3).
///
/// A store written before the Viewer role was removed may still hold
/// `"role":"viewer"` rows. Loading already folds them into DISABLED
/// Members flagged `was_viewer` (fail closed — see [`StoredConnectUser`]);
/// this persists that rewrite once, bumps each account's token epoch so
/// every session minted as a Viewer is dead across restarts, and appends
/// one auth-audit line per account:
/// `{"event":"role-removed","user":<name>,"outcome":"viewer-disabled",
///   "ingress":"boot","ip":"-","client":"daemon"}`.
///
/// Returns the migrated usernames (empty — and no write — when there is
/// nothing to migrate, the normal boot). Errors only when the store can't
/// be read or written; the daemon logs that and keeps booting, and the
/// rows stay disabled in memory either way.
pub fn migrate_removed_viewers() -> Result<Vec<String>, String> {
    let migrated = {
        let _g = store_lock();
        let mut store = load_store()?;
        let mut names = Vec::new();
        for user in store.users.iter_mut() {
            if user.legacy_viewer_unmigrated {
                user.legacy_viewer_unmigrated = false;
                user.disabled = true;
                user.was_viewer = true;
                user.token_epoch = user.token_epoch.wrapping_add(1);
                names.push(user.username.clone());
            }
        }
        if names.is_empty() {
            return Ok(names);
        }
        save_store(&store)?;
        names
    };
    for name in &migrated {
        revoke_user_sessions_because(name, EndReason::Disabled);
        crate::auth_audit::record(&crate::auth_audit::AuditEvent::new(
            "role-removed",
            name,
            "viewer-disabled",
            "boot",
            "-",
            "daemon",
        ));
    }
    crate::workspace::context_layers::refresh_users_roster_after_people_change();
    Ok(migrated)
}

/// K2 Cloud S1: set/clear the forced-password-rotation flag on an
/// account. A raw store mutation for the provision flows (`users/add`
/// with `mustChangePassword`, the boot seed-users file) — it does NOT
/// bump the token epoch or revoke sessions (at provision time none
/// exist; restriction of live sessions is the ROUTE layer's job while
/// the flag is set). Errors when the user doesn't exist.
pub fn set_must_change_password(username: &str, must: bool) -> Result<(), String> {
    let username = normalize_username(username)?;
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        // A fixed password is never temporary (M3).
        user.must_change_password = must && !user.fixed_password;
        Ok(())
    })
}

/// K2 Cloud S1: whether `username` currently has a forced password
/// rotation pending. `false` for unknown users / unreadable stores —
/// callers use this to DECORATE (login/whoami payloads) and to RESTRICT
/// (the dispatcher's session gate); an unknown user never reaches either
/// with a valid session, so false is the safe default.
pub fn must_change_password(username: &str) -> bool {
    let Ok(normalized) = normalize_username(username) else {
        return false;
    };
    let Ok(store) = load_store() else {
        return false;
    };
    store
        .users
        .iter()
        .find(|u| u.username == normalized)
        .map(|u| u.must_change_password && !u.fixed_password)
        .unwrap_or(false)
}

/// Whether `username` has a fixed password ([`ConnectUser::fixed_password`]).
/// `false` for an unknown user or an unreadable store.
pub fn is_fixed_password(username: &str) -> bool {
    let Ok(normalized) = normalize_username(username) else { return false };
    let Ok(store) = load_store() else { return false };
    store.users.iter().any(|u| u.username == normalized && u.fixed_password)
}

/// Set or clear a login's fixed password. Clearing the temporary-password
/// flag with it (a fixed password is never temporary). Errors for an
/// unknown user.
pub fn set_fixed_password(username: &str, fixed: bool) -> Result<(), String> {
    let username = normalize_username(username)?;
    update_store(|store| {
        let user = store
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .ok_or_else(|| format!("user '{username}' not found"))?;
        user.fixed_password = fixed;
        if fixed {
            user.must_change_password = false;
        }
        Ok(())
    })
}

/// The usernames that have a forced password rotation pending (a
/// temporary password), read once. `GET /cli/users` marks those rows
/// "Temporary password" without a store read per row.
pub fn must_change_password_usernames() -> Result<std::collections::HashSet<String>, String> {
    let store = load_store()?;
    Ok(store
        .users
        .iter()
        .filter(|u| u.must_change_password)
        .map(|u| u.username.clone())
        .collect())
}

/// Look up the stored role for `username`. `None` when the user doesn't
/// exist (or the store can't be read). Used by the route layer to resolve
/// a target's role before an `can_act_on` check.
pub fn role_for_user(username: &str) -> Option<Role> {
    let normalized = normalize_username(username).ok()?;
    let store = load_store().ok()?;
    store
        .users
        .iter()
        .find(|u| u.username == normalized)
        .map(|u| u.role)
}

/// Is `username` a live account that is an Owner or an Admin right now? `false`
/// for a disabled or removed account, a Member, and a store that can't be read
/// (fail closed).
pub fn is_active_owner_or_admin(username: &str) -> bool {
    let Ok(normalized) = normalize_username(username) else {
        return false;
    };
    let Ok(store) = load_store() else {
        return false;
    };
    store.users.iter().any(|u| u.username == normalized && !u.disabled && matches!(u.role, Role::Owner | Role::Admin))
}

/// The current account-state needed to re-assert a persisted session on
/// EVERY validate (K2 Connect #4): `(disabled, token_epoch)`. `None` when
/// the user doesn't exist (removed) or the store can't be read — both of
/// which `validate_session` treats as "reject, fail closed".
fn user_auth_state_role(username: &str) -> Option<(bool, u64, Role)> {
    let normalized = normalize_username(username).ok()?;
    let store = load_store().ok()?;
    store
        .users
        .iter()
        .find(|u| u.username == normalized)
        .map(|u| (u.disabled, u.token_epoch, u.role))
}

/// A live login session's `(username, role)`, both from ONE read of the
/// user store (security review L6). `None` for anything that isn't a live
/// session, an account that is gone, and an unreadable store.
pub fn validate_session_role(token: &str) -> Option<(String, Role)> {
    validate_session_record(token).map(|v| (v.username, v.role))
}

/// The login store exists but can't be read or parsed: callers that gate
/// on a role refuse (503) instead of passing the request on (L6).
pub fn store_unreadable() -> bool {
    store_path().exists() && load_store().is_err()
}

fn user_auth_state(username: &str) -> Option<(bool, u64)> {
    let normalized = normalize_username(username).ok()?;
    let store = load_store().ok()?;
    store
        .users
        .iter()
        .find(|u| u.username == normalized)
        .map(|u| (u.disabled, u.token_epoch))
}

/// Resolve the effective role for a session `token` (K2SO #629). Returns
/// the connect-user's stored role for a live session, else `None`.
///
/// NOTE: the OWNER (host daemon-token holder) is ALWAYS `Role::Owner`, but
/// that authority lives in the daemon token — NOT in any session — so the
/// route layer maps the owner token to `Role::Owner` BEFORE calling this.
/// This function only handles connect-user *session* tokens.
pub fn role_for_session(token: &str) -> Option<Role> {
    let username = validate_session(token)?;
    role_for_user(&username)
}

/// Verify a username+password against the store. Returns `true` only for
/// a known, NON-disabled account whose password matches.
///
/// **Anti-enumeration:** always runs an argon2 verify even when the user
/// is unknown (against a throwaway hash) so the response time doesn't
/// leak whether the username exists. No early return on miss.
pub fn verify(username: &str, password: &str) -> bool {
    // Normalize without leaking via early-return: an invalid username can
    // never match a stored (already-normalized) one, but we still do the
    // dummy hash work below before returning.
    let normalized = normalize_username(username).ok();

    let store = load_store().unwrap_or_default();

    // A reserved name (a login made before 0.46.6) never signs in: it
    // takes the unknown-user branch, with the same argon2 cost.
    let found = normalized
        .as_ref()
        .filter(|n| !is_reserved_username(n))
        .and_then(|n| store.users.iter().find(|u| &u.username == n));

    // A process-wide dummy hash so the unknown/disabled branches incur the
    // same argon2 cost as a real verify — blunting user-enumeration timing.
    let dummy = dummy_hash();

    match found {
        Some(user) if !user.disabled => verify_hash(password, &user.password_hash),
        Some(_) => {
            // Disabled: still burn a hash cycle, then fail.
            let _ = verify_hash(password, dummy);
            false
        }
        None => {
            // Unknown user: run a verify against a fixed dummy hash so the
            // timing matches the found-user path. Result is discarded.
            let _ = verify_hash(password, dummy);
            false
        }
    }
}

/// The process-wide dummy hash [`verify`] checks an unknown or disabled
/// name against: made like every stored hash ([`hash_password`], the same
/// argon2 parameters), so both paths cost the same.
pub(crate) fn dummy_hash() -> &'static str {
    static DUMMY_HASH: OnceLock<String> = OnceLock::new();
    DUMMY_HASH.get_or_init(build_dummy_hash)
}

fn build_dummy_hash() -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(b"k2-dummy-verify-target", &salt)
        .map(|h| h.to_string())
        // Fall back to a baked PHC-shaped string only if hashing fails
        // (effectively never); verify against it will just return false.
        .unwrap_or_else(|_| String::from("$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"))
}

// ─────────────────────────────────────────────────────────────────────
// Persisted session + lockout store (K2 Connect #4)
// ─────────────────────────────────────────────────────────────────────
//
// Sessions + the brute-force lockout counter live in a SEPARATE 0600
// store, `~/.k2/connect-sessions.json`, written via the same tmp+rename +
// restrict_mode pattern as the credential store. Persisting them is what
// lets a remote-daemon update NOT log everyone out (Fix #1) while a
// disabled/removed/role-changed/password-changed user is STILL cut within
// ~5s — and survives a restart — via the per-user `token_epoch` that
// `validate_session` re-asserts on every call.
//
// **On disk the session holds `SHA-256(token)`, never the live token.** A
// stolen store yields only non-replayable digests. Every record is
// versioned; an unknown version (or a legacy raw-token row) fails CLOSED.

/// Current on-disk session-record version. Bump when the record shape
/// changes incompatibly; older/unknown versions fail closed on load.
const SESSION_RECORD_VERSION: u32 = 1;

/// A persisted login session for a connect-user. The token itself NEVER
/// touches disk — only its SHA-256 digest (hex) does.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionRecord {
    /// On-disk record version. A record whose `version` !=
    /// [`SESSION_RECORD_VERSION`] is dropped on load (fail closed).
    version: u32,
    /// Owning connect-user (normalized username).
    username: String,
    /// Hex-encoded `SHA-256(token)`. The presented token is hashed and
    /// constant-time-compared against this; the raw token is never stored.
    token_digest: String,
    /// RFC3339 issue time.
    created_at: DateTime<Utc>,
    /// RFC3339 hard expiry. After this the record is invalid + reaped.
    expires_at: DateTime<Utc>,
    /// The user's `token_epoch` captured at issue. `validate_session`
    /// rejects the record if it != the user's CURRENT epoch — the durable,
    /// restart-surviving revocation cross-check.
    token_epoch: u64,
    /// Best-effort source IP at issue (device/sessions view + per-device
    /// revoke, future). Optional; absent on older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created_ip: Option<String>,
    /// Best-effort User-Agent at issue. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_agent: Option<String>,
    /// Stable per-session id (uuid v4) minted at issue — groundwork for
    /// per-window kick (presence S3; PRD §5.2 records ids now, surfaces
    /// them later). `#[serde(default)]` → empty string on legacy records
    /// that predate the field; no route exposes it yet.
    #[serde(default)]
    session_id: String,
    /// Companion device sign-in (phone-web-off, 2026-10-24): set only on a
    /// session minted by redeeming a pairing code
    /// ([`create_device_session`]). Such a session slides
    /// ([`DEVICE_SESSION_TTL_DAYS`] from its last use) and is what lets a
    /// paired phone through the "web access off" wall. `None` on every
    /// password login. Older daemons ignore the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<DeviceBinding>,
    /// 0.46.20 (cross-brand sign-in): the brand id of another brand's
    /// K5-family app that signed in through this server's sign-in address
    /// while "Let other K5-family apps sign in" was on. Turning the switch
    /// off ends every session that has one ([`revoke_other_app_sessions`]).
    /// `None` on every other login. Older daemons ignore the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    other_app: Option<String>,
}

/// The phone a device session was paired to. Never a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DeviceBinding {
    /// The stable install id the Companion sent (`[A-Za-z0-9._:-]`, ≤128).
    id: String,
    /// The phone's display name (trimmed, ≤80, no control or bidi
    /// characters).
    name: String,
    /// Who made the pairing code it was redeemed with (`owner-token` or
    /// `user:<name>`, security review F2). Absent on records written
    /// before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paired_by: Option<String>,
    /// 0.46.20: the pairing code was made with a person's own check: the
    /// login itself (its password typed again), or the owner token after
    /// this computer's own user check (Touch ID or the Mac's password; an
    /// owner login's password on a Linux server). Absent (false) on every
    /// record written before the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    paired_with_presence: bool,
    /// 0.46.20: a phone paired from the owner token before the check
    /// existed, to the owner's own linked login (an Owner or Admin login in
    /// `ownerAccounts` at the first start of this version), kept working by
    /// [`review_owner_token_phones`]. Stamped once; never for a login linked
    /// later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    grandfathered: bool,
}

impl DeviceBinding {
    /// Paired with a person's own check (`paired_with_presence`), kept by
    /// the owner, or kept automatically at the update (`grandfathered`). A
    /// login's own pairing always counts (a login pairs only itself, with
    /// its password), records from before the field included.
    fn with_presence(&self) -> bool {
        self.paired_with_presence || self.grandfathered || self.paired_by.as_deref().is_some_and(|p| p.starts_with("user:"))
    }
}

/// A device session that ended (revoked, signed out, expired, its login's
/// sessions ended or replaced by a re-pair): only the token digest, so a
/// phone presenting it again gets `device_session_ended` instead of the
/// generic invalid-token answer. Kept [`ENDED_DEVICE_KEEP_DAYS`].
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndedDevice {
    digest: String,
    ended_at: DateTime<Utc>,
}

/// Per-username failed-attempt + lockout state as daemons before 0.46.20
/// kept it. Read and written back unchanged (an older daemon still reads
/// it after a downgrade); unlock clears it. The lockout itself is
/// [`crate::signin_guard`] now.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct LockEntry {
    /// Consecutive failed password attempts since the last success/clear.
    #[serde(default)]
    failed_count: u32,
    /// If `Some`, the username is locked until this instant. While locked,
    /// attempts are rejected WITHOUT checking the password and do NOT
    /// extend the lock.
    #[serde(default)]
    locked_until: Option<DateTime<Utc>>,
}

/// On-disk shape of `~/.k2/connect-sessions.json`: versioned envelope
/// holding the live session records + the per-username lockout map.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionStore {
    /// Envelope version. An unknown version fails CLOSED (treated as an
    /// empty store → everyone is forced to re-login, the safe default).
    version: u32,
    #[serde(default)]
    sessions: Vec<SessionRecord>,
    #[serde(default)]
    locks: HashMap<String, LockEntry>,
    /// phone-web-off: digests of ended device sessions (see
    /// [`EndedDevice`]). Older daemons drop the field on their next write;
    /// those tokens then answer as unknown, never as live.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ended_devices: Vec<EndedDevice>,
    /// 0.46.20: [`review_owner_token_phones`] ran on this store (once).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    owner_phones_reviewed: bool,
    /// 0.47.1 (session-end-reason-v1): why each session this update removes
    /// ended, by token digest ([`SessionStore::mark_ended`]). Never on
    /// disk; [`update_sessions_locked`] writes the tombstones
    /// ([`SessionEndRow`]) from it. A removal with no mark is `revoked`.
    #[serde(skip)]
    end_reasons: HashMap<String, EndReason>,
}

impl SessionStore {
    /// Note why the session with this digest ended (the first reason
    /// noted in one update wins).
    fn mark_ended(&mut self, digest: &str, reason: EndReason) {
        self.end_reasons.entry(digest.to_string()).or_insert(reason);
    }

    /// Remove the record at `idx`, noting why it ended.
    fn end_at(&mut self, idx: usize, reason: EndReason) -> SessionRecord {
        let rec = self.sessions.remove(idx);
        self.mark_ended(&rec.token_digest, reason);
        rec
    }
}

impl Default for SessionStore {
    fn default() -> Self {
        Self {
            version: SESSION_RECORD_VERSION,
            sessions: Vec::new(),
            locks: HashMap::new(),
            ended_devices: Vec::new(),
            owner_phones_reviewed: false,
            end_reasons: HashMap::new(),
        }
    }
}

/// Path to `~/.k2/connect-sessions.json`.
pub fn sessions_store_path() -> PathBuf {
    config_dir().join("connect-sessions.json")
}

/// The temp file `save_sessions` writes before renaming into place
/// (`~/.k2/connect-sessions.json.tmp.<pid>`).
fn sessions_store_tmp_path_inner() -> PathBuf {
    config_dir().join(format!("connect-sessions.json.tmp.{}", std::process::id()))
}

/// Test seam: the session store's temp-write path for THIS process.
/// Tests inject a write failure by pre-creating it as a non-empty
/// directory (EISDIR fails even for root; chmod does not).
#[cfg(any(test, feature = "test-util"))]
pub fn sessions_store_tmp_path() -> PathBuf {
    sessions_store_tmp_path_inner()
}

/// Compute the hex SHA-256 digest of a session token.
fn token_digest(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    let out = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Load the session store. A missing/empty file yields an empty (default)
/// store. A malformed file is an error (fail loud). An envelope whose
/// `version` is unknown fails CLOSED: we return an EMPTY store (every
/// session invalid → forced re-login) rather than trusting records we
/// can't interpret. Any individual record with the wrong version, an
/// empty digest, or a raw-token shape is dropped on load (fail closed).
fn load_sessions() -> Result<SessionStore, String> {
    let file = sessions_store_path();
    if !file.exists() {
        return Ok(SessionStore::default());
    }
    let raw = fs::read_to_string(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
    if raw.trim().is_empty() {
        return Ok(SessionStore::default());
    }
    let mut store: SessionStore =
        serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", file.display()))?;
    // FAIL CLOSED on an unknown envelope version — don't trust records we
    // can't interpret; force a clean re-login instead.
    if store.version != SESSION_RECORD_VERSION {
        crate::log_debug!(
            "[connect_users] WARN unknown session-store version {} (expected {}); failing closed (empty)",
            store.version,
            SESSION_RECORD_VERSION
        );
        return Ok(SessionStore::default());
    }
    // FAIL CLOSED per-record: drop any record with the wrong version or an
    // empty/missing digest (e.g. a hand-rolled legacy raw-token row, which
    // has no `token_digest`, deserializes to empty → dropped).
    store
        .sessions
        .retain(|r| r.version == SESSION_RECORD_VERSION && !r.token_digest.is_empty());
    Ok(store)
}

/// Persist the session store via tmp+rename then chmod 0600.
fn save_sessions(store: &SessionStore) -> Result<(), String> {
    let dir = config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let file = sessions_store_path();
    let tmp = sessions_store_tmp_path_inner();
    let body = serde_json::to_string_pretty(store).map_err(|e| format!("serialize store: {e}"))?;
    fs::write(&tmp, body.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    restrict_mode(&tmp);
    fs::rename(&tmp, &file).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", file.display())
    })?;
    restrict_mode(&file);
    AUTH_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// Load-modify-save the session store under a process lock so concurrent
/// session mutations + lockout updates don't clobber each other. Separate
/// from `update_store`'s lock (different file) but the same discipline.
///
/// Home M2 (MS44 b / MS82): the file is rewritten ONLY when `f` actually
/// changed a record. `validate_session` runs here on every authed request
/// and on every socket's 5 s re-check; on the steady path it changes
/// nothing, so it no longer rewrites the file (several clients × several
/// sockets used to mean a few full rewrites a second under this one lock).
/// Any real change — a new session, a revoke, an expired or stale record
/// reaped, a lockout update — still saves exactly as before.
///
/// 0.46.3: every session this call ENDED (logout, revoke, an expired or
/// stale record dropped, the reaper) takes its phone push registrations
/// with it ([`end_push_registrations`]) — one hook, so no end path can
/// forget. It runs after the session lock is released.
///
/// 0.46.9: each dropped phone logs one `[push]` line; this plain form says
/// `session_ended`. [`update_sessions_because`] names the reason (logout,
/// revoke, expiry).
fn update_sessions<R>(f: impl FnOnce(&mut SessionStore) -> Result<R, String>) -> Result<R, String> {
    update_sessions_because(PushReason::SessionEnded, |store, _| f(store))
}

/// [`update_sessions`] with the reason the phone push registrations of the
/// sessions it ends are logged under. `f` may change the reason (one
/// lookup can end a record because it expired or because it was revoked).
fn update_sessions_because<R>(
    why: PushReason,
    f: impl FnOnce(&mut SessionStore, &mut PushReason) -> Result<R, String>,
) -> Result<R, String> {
    let mut why = why;
    let (r, ended) = update_sessions_locked(|store| f(store, &mut why))?;
    end_push_registrations(&ended, why);
    Ok(r)
}

/// [`update_sessions`] under the session lock: also returns the digests
/// of the records the call removed (empty when nothing ended).
fn update_sessions_locked<R>(
    f: impl FnOnce(&mut SessionStore) -> Result<R, String>,
) -> Result<(R, Vec<String>), String> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _g = LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let mut store = load_sessions()?;
    let before = serde_json::to_vec(&store).map_err(|e| format!("serialize store: {e}"))?;
    let digests_before: Vec<String> = store.sessions.iter().map(|s| s.token_digest.clone()).collect();
    let devices_before: Vec<String> =
        store.sessions.iter().filter(|s| s.device.is_some()).map(|s| s.token_digest.clone()).collect();
    let r = f(&mut store)?;
    note_ended_devices(&mut store, &devices_before);
    let after = serde_json::to_vec(&store).map_err(|e| format!("serialize store: {e}"))?;
    let mut ended: Vec<String> = Vec::new();
    if before != after {
        save_sessions(&store)?;
        let live: std::collections::HashSet<&str> =
            store.sessions.iter().map(|s| s.token_digest.as_str()).collect();
        ended = digests_before.into_iter().filter(|d| !live.contains(d.as_str())).collect();
    }
    if !ended.is_empty() {
        // 0.47.1 (session-end-reason-v1): one tombstone per ended session, with
        // the reason its end site noted (`revoked` when none did).
        let now = Utc::now();
        let rows: Vec<SessionEndRow> = ended
            .iter()
            .map(|d| SessionEndRow {
                digest: d.clone(),
                reason: store.end_reasons.get(d).copied().unwrap_or(EndReason::Revoked).as_wire().to_string(),
                ended_at: now,
                kind: if devices_before.contains(d) { SESSION_KIND_DEVICE } else { SESSION_KIND_PASSWORD }.to_string(),
            })
            .collect();
        record_session_ends(rows);
    }
    Ok((r, ended))
}

/// phone-web-off: every device session `f` removed (any reason) leaves a
/// tombstone; tombstones older than [`ENDED_DEVICE_KEEP_DAYS`] or past
/// [`MAX_ENDED_DEVICES`] (oldest first) go. Changes nothing on the steady
/// path, so it never forces a rewrite by itself.
fn note_ended_devices(store: &mut SessionStore, devices_before: &[String]) {
    let now = Utc::now();
    if !devices_before.is_empty() {
        let live: std::collections::HashSet<&str> = store.sessions.iter().map(|s| s.token_digest.as_str()).collect();
        let gone: Vec<String> = devices_before.iter().filter(|d| !live.contains(d.as_str())).cloned().collect();
        for d in gone {
            if !store.ended_devices.iter().any(|e| e.digest == d) {
                store.ended_devices.push(EndedDevice { digest: d, ended_at: now });
            }
        }
    }
    let cutoff = now - Duration::days(ENDED_DEVICE_KEEP_DAYS);
    if store.ended_devices.iter().any(|e| e.ended_at <= cutoff) {
        store.ended_devices.retain(|e| e.ended_at > cutoff);
    }
    if store.ended_devices.len() > MAX_ENDED_DEVICES {
        store.ended_devices.sort_by_key(|e| e.ended_at);
        let extra = store.ended_devices.len() - MAX_ENDED_DEVICES;
        store.ended_devices.drain(..extra);
    }
}

// ─────────────────────────────────────────────────────────────────────
// Why a session ended (session-end-reason-v1, 0.47.1)
// ─────────────────────────────────────────────────────────────────────
//
// Every Connect session (a password login's or a paired phone's) that ends
// leaves a tombstone in `~/.k2/connect-session-ends.json`: the token's
// SHA-256 digest (never the token), the reason, when, and the kind. A
// request that presents the ended token keeps today's refusal and gains
// `details: {reason, endedAt}` (the daemon's `session_end_stamp`). Kept
// [`SESSION_END_KEEP_DAYS`]; the session reaper prunes it
// ([`prune_session_ends`]). Its own file, so a downgrade that rewrites
// `connect-sessions.json` leaves it alone.

/// Why a Connect session ended. The wire words are the phone's contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// A password login's session reached its fixed 7 days.
    Expired,
    /// A paired phone's session reached 180 days from pairing.
    MaxAge,
    /// A paired phone's session went 30 days unused.
    Unused,
    PasswordChanged,
    RoleChanged,
    Disabled,
    Removed,
    /// Ended by someone (a kick, an unpair, the other-brand switch turned
    /// off), or found stale when used.
    Revoked,
    /// The same phone (device id) paired or signed in again.
    Repaired,
    /// A person's 21st phone ended their least recently used one: replaced
    /// by a newer sign-in or pairing.
    Evicted,
    LoggedOut,
    /// Found stale when used while the login store couldn't be read, so
    /// which change ended it isn't known (the session ends all the same).
    Unknown,
    /// Not an end: the pair-again refusal for a phone paired from the owner
    /// token without the check (the session stays live). Listed so phones
    /// read one enum; never written as a tombstone.
    OwnerKeepRequired,
}

impl EndReason {
    pub fn as_wire(self) -> &'static str {
        match self {
            EndReason::Expired => "expired",
            EndReason::MaxAge => "max_age",
            EndReason::Unused => "unused",
            EndReason::PasswordChanged => "password_changed",
            EndReason::RoleChanged => "role_changed",
            EndReason::Disabled => "disabled",
            EndReason::Removed => "removed",
            EndReason::Revoked => "revoked",
            EndReason::Repaired => "repaired",
            EndReason::Evicted => "evicted",
            EndReason::LoggedOut => "logged_out",
            EndReason::Unknown => "unknown",
            EndReason::OwnerKeepRequired => "owner_keep_required",
        }
    }
}

/// Tombstones are kept this long, then the reaper drops them and the
/// token answers like one never issued.
pub const SESSION_END_KEEP_DAYS: i64 = 30;
/// At most this many tombstones (oldest dropped first).
pub const MAX_SESSION_ENDS: usize = 4096;
/// [`SessionEnd::kind`] of a password login's session.
pub const SESSION_KIND_PASSWORD: &str = "password";
/// [`SessionEnd::kind`] of a paired phone's (device) session.
pub const SESSION_KIND_DEVICE: &str = "device";
const SESSION_ENDS_VERSION: u32 = 1;

/// One ended session on disk. The reason and kind are kept as words so a
/// newer daemon's reason never makes an older one fail to read the file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionEndRow {
    digest: String,
    reason: String,
    ended_at: DateTime<Utc>,
    kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionEndsFile {
    version: u32,
    #[serde(default)]
    ends: Vec<SessionEndRow>,
}

/// Why and when a presented token's session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEnd {
    /// An [`EndReason`] wire word.
    pub reason: String,
    pub ended_at: DateTime<Utc>,
    /// [`SESSION_KIND_PASSWORD`] or [`SESSION_KIND_DEVICE`].
    pub kind: String,
}

/// Path to `~/.k2/connect-session-ends.json`.
pub fn session_ends_path() -> PathBuf {
    config_dir().join("connect-session-ends.json")
}

fn session_ends_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|p| p.into_inner())
}

/// Read the tombstones. Missing or empty: none. An unknown version or a
/// file that won't parse reads as none (a token then just gets no reason).
fn load_session_ends() -> Vec<SessionEndRow> {
    let file = session_ends_path();
    let Ok(raw) = fs::read_to_string(&file) else { return Vec::new() };
    if raw.trim().is_empty() {
        return Vec::new();
    }
    match serde_json::from_str::<SessionEndsFile>(&raw) {
        Ok(f) if f.version == SESSION_ENDS_VERSION => f.ends,
        Ok(f) => {
            crate::log_debug!("[connect_users] session ends file version {} unknown; ignored", f.version);
            Vec::new()
        }
        Err(e) => {
            crate::log_debug!("[connect_users] WARN session ends file unreadable: {e}");
            Vec::new()
        }
    }
}

/// Write the tombstones: temp file + rename, 0600 (as the session store).
fn save_session_ends(ends: Vec<SessionEndRow>) -> Result<(), String> {
    let dir = config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let file = session_ends_path();
    let tmp = dir.join(format!("connect-session-ends.json.tmp.{}", std::process::id()));
    let body = serde_json::to_string_pretty(&SessionEndsFile { version: SESSION_ENDS_VERSION, ends })
        .map_err(|e| format!("serialize session ends: {e}"))?;
    fs::write(&tmp, body.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    restrict_mode(&tmp);
    fs::rename(&tmp, &file).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", file.display())
    })?;
    restrict_mode(&file);
    Ok(())
}

/// Drop rows past [`SESSION_END_KEEP_DAYS`] and over [`MAX_SESSION_ENDS`]
/// (oldest first). Returns how many went.
fn trim_session_ends(ends: &mut Vec<SessionEndRow>, now: DateTime<Utc>) -> usize {
    let before = ends.len();
    let cutoff = now - Duration::days(SESSION_END_KEEP_DAYS);
    ends.retain(|e| e.ended_at > cutoff);
    if ends.len() > MAX_SESSION_ENDS {
        ends.sort_by_key(|e| e.ended_at);
        let extra = ends.len() - MAX_SESSION_ENDS;
        ends.drain(..extra);
    }
    before - ends.len()
}

/// Add tombstones (a digest already there keeps its first reason). Never
/// fatal to the session change that ended them: a write failure is logged.
fn record_session_ends(rows: Vec<SessionEndRow>) {
    if rows.is_empty() {
        return;
    }
    let _g = session_ends_lock();
    let mut ends = load_session_ends();
    for row in rows {
        if !ends.iter().any(|e| e.digest == row.digest) {
            ends.push(row);
        }
    }
    trim_session_ends(&mut ends, Utc::now());
    if let Err(e) = save_session_ends(ends) {
        crate::log_debug!("[connect_users] WARN session end reasons not saved: {e}");
    }
}

/// The session reaper's step: drop tombstones older than
/// [`SESSION_END_KEEP_DAYS`]. Returns how many went; rewrites the file only
/// when one did.
pub fn prune_session_ends() -> usize {
    let _g = session_ends_lock();
    let mut ends = load_session_ends();
    let gone = trim_session_ends(&mut ends, Utc::now());
    if gone > 0 {
        if let Err(e) = save_session_ends(ends) {
            crate::log_debug!("[connect_users] WARN session end reasons not pruned: {e}");
            return 0;
        }
    }
    gone
}

/// Why and when `token`'s session ended, when it is a session token that
/// ended within [`SESSION_END_KEEP_DAYS`]. `None` for anything else: a live
/// session, a token never issued, a pruned tombstone, any other credential.
/// Read-only.
pub fn session_end(token: &str) -> Option<SessionEnd> {
    if !looks_like_session_token(token) {
        return None;
    }
    let presented = token_digest(token);
    let cutoff = Utc::now() - Duration::days(SESSION_END_KEEP_DAYS);
    let mut found = None;
    for e in load_session_ends() {
        let eq: bool = e.digest.as_bytes().ct_eq(presented.as_bytes()).into();
        if eq && e.ended_at > cutoff {
            found = Some(SessionEnd { reason: e.reason, ended_at: e.ended_at, kind: e.kind });
        }
    }
    found
}

/// Test seam: move every tombstone's end time back `days` (to reach the
/// reaper's keep window in tests).
#[cfg(any(test, feature = "test-util"))]
pub fn age_session_ends_for_test(days: i64) {
    let _g = session_ends_lock();
    let mut ends = load_session_ends();
    for e in ends.iter_mut() {
        e.ended_at -= Duration::days(days);
    }
    save_session_ends(ends).expect("save aged session ends");
}

/// The reason an expired record ended: a password login's fixed days
/// (`expired`), or for a phone, 180 days from pairing (`max_age`) or 30 days
/// unused (`unused`).
fn expiry_reason(rec: &SessionRecord) -> EndReason {
    if rec.device.is_none() {
        EndReason::Expired
    } else if rec.expires_at >= rec.created_at + Duration::days(DEVICE_SESSION_MAX_DAYS) {
        EndReason::MaxAge
    } else {
        EndReason::Unused
    }
}

/// 0.46.3: drop the phone push registrations made by these ended sessions
/// (`push_devices.session_sid` = the session's `cu_…` id), so a signed-out,
/// revoked or expired login stops getting this server's pushes. Never
/// fatal to the session change: a failure is logged and the reaper's sweep
/// ([`prune_push_devices_without_live_session`]) catches the row later. No
/// open DB (a process that never opened it) means nothing to drop here.
fn end_push_registrations(ended_digests: &[String], why: PushReason) {
    if ended_digests.is_empty() {
        return;
    }
    let Some(db) = crate::db::try_shared() else {
        return;
    };
    let sids: Vec<String> = ended_digests.iter().map(|d| sid_from_digest(d)).collect();
    let conn = db.lock();
    match crate::push_devices::remove_devices_for_sessions(&conn, &sids, why) {
        Ok(0) => {}
        Ok(n) => crate::log_debug!("[connect_users] ended sessions dropped {n} push device(s)"),
        Err(e) => crate::log_debug!("[connect_users] WARN push devices not dropped: {e}"),
    }
}

/// 0.46.3 sweep backstop for push registrations (boot + every session
/// reaper tick): drop push devices whose login session is gone without an
/// end event reaching [`update_sessions`] — the session file reset, lost
/// or failed closed, or an epoch bump on a session never presented again.
/// A session counts as live when its record exists, has not expired, and
/// its user exists, is enabled and still has the record's epoch (exactly
/// what [`validate_session`] accepts). Legacy rows (registered before
/// migration 0195, no session link) follow
/// [`crate::push_devices::prune_devices_without_live_session`]'s policy.
/// `Err` (and nothing dropped) when the session store cannot be read.
pub fn prune_push_devices_without_live_session() -> Result<usize, String> {
    // Taken BEFORE the read: a row registered at or after this second may
    // belong to a session newer than the snapshot, so the prune skips it.
    let taken_at = Utc::now();
    let (live_sids, live_users) = live_sessions_at(taken_at)?;
    let legacy_cutoff = (taken_at - Duration::days(SESSION_TTL_DAYS)).timestamp();
    let db = crate::db::try_shared().ok_or_else(|| "database not open".to_string())?;
    let conn = db.lock();
    crate::push_devices::prune_devices_without_live_session(
        &conn,
        &live_sids,
        &live_users,
        legacy_cutoff,
        taken_at.timestamp(),
    )
}

/// The live sessions at `at`: their `cu_…` ids and their users. A session
/// counts as live when its record exists, has not expired, and its user
/// exists, is enabled and still has the record's epoch (exactly what
/// [`validate_session`] accepts). `Err` when the store can't be read.
fn live_sessions_at(
    at: DateTime<Utc>,
) -> Result<(std::collections::HashSet<String>, std::collections::HashSet<String>), String> {
    // tmp+rename writes: a plain read sees a whole store.
    let store = load_sessions()?;
    let mut live_sids = std::collections::HashSet::new();
    let mut live_users = std::collections::HashSet::new();
    let mut states: HashMap<String, Option<(bool, u64)>> = HashMap::new();
    for rec in &store.sessions {
        if rec.expires_at <= at {
            continue;
        }
        let state = states
            .entry(rec.username.clone())
            .or_insert_with(|| user_auth_state(&rec.username));
        if matches!(state, Some((disabled, epoch)) if !*disabled && *epoch == rec.token_epoch) {
            live_sids.insert(sid_from_digest(&rec.token_digest));
            live_users.insert(rec.username.clone());
        }
    }
    Ok((live_sids, live_users))
}

/// The `cu_…` ids of the sessions live right now: the push send-time
/// re-check ([`crate::push_devices::recheck_for_send`], 0.46.9). Read-only:
/// never rewrites the store.
pub fn live_push_session_sids() -> Result<std::collections::HashSet<String>, String> {
    Ok(live_sessions_at(Utc::now())?.0)
}

/// The usernames with at least one live login session right now (desktop,
/// browser or paired phone): Home chat holds a person's Sew session only
/// while this lists them (prd-home-people-channels-v1 HP-24). Read-only.
pub fn live_session_usernames() -> Result<std::collections::HashSet<String>, String> {
    Ok(live_sessions_at(Utc::now())?.1)
}

// ─────────────────────────────────────────────────────────────────────
// Brute-force lockout (persisted, per-username)
// ─────────────────────────────────────────────────────────────────────

/// The outcome of a credential check routed through the lockout gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginOutcome {
    /// Credentials verified; this device's count has been cleared.
    Ok,
    /// The login is locked for this client; the password was NOT checked.
    LockedOut,
    /// Wrong credentials (unknown user, disabled, or bad password). The
    /// failure has been recorded and may have just triggered a lockout.
    BadCreds,
}

/// [`LoginOutcome`] plus how long this client must wait: set on
/// `LockedOut`, and on the `BadCreds` that just locked it (the answer to
/// that very attempt is the lock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    pub outcome: LoginOutcome,
    pub retry_after_secs: Option<i64>,
}

/// Normalized username, or trim+lowercase when [`normalize_username`] rejects
/// the string. The account key for [`check_and_record`], [`clear_lockout`],
/// and [`is_locked`]: a name that matches no login is counted under it
/// exactly like a real one ([`crate::signin_guard`]).
fn lockout_key(username: &str) -> String {
    normalize_username(username).unwrap_or_else(|_| username.trim().to_ascii_lowercase())
}

/// Verify `password` for `username` THROUGH the brute-force lockout gate.
/// This is the single entry point the login + change-password paths use
/// so the policy can never be bypassed.
///
/// Policy ([`crate::signin_guard`], 0.46.20): 5 wrong passwords in 15
/// minutes from one client lock that (login, client) pair; 20 from every
/// client lock the login for everyone; 30 from one client against any
/// logins block that client. A locked attempt is refused WITHOUT checking
/// the password and doesn't extend the lock. A success clears only its
/// own pair.
///
/// The lockout is keyed by the *normalized* username so casing can't be
/// used to dodge the counter. An un-normalizable username is keyed under
/// its lossy lowercase form, so junk is counted too.
pub fn check_and_record(username: &str, password: &str) -> LoginOutcome {
    check_and_record_from(username, password, None)
}

/// [`check_and_record`] with the client's address (a vouched address, see
/// [`crate::signin_guard`]): the pair and per-address counters key on it.
/// `None` counts as "no address" (this machine, or an unvouched path).
pub fn check_and_record_from(username: &str, password: &str, ip: Option<&str>) -> LoginOutcome {
    check_gated(username, password, ip, true, None).outcome
}

/// The sign-in check with everything the door knows: the vouched client
/// address, and the login this client proved a sign-in to within the last
/// 30 days (`known_for`, from the door's signed device cookie). A known
/// device may try during the all-address lock, under its own pair limit.
pub fn check_signin(username: &str, password: &str, ip: Option<&str>, known_for: Option<&str>) -> Checked {
    check_gated(username, password, ip, true, known_for)
}

/// [`check_and_record_from`] for a credential only a login that must
/// change its password may use (the Companion's change-password ticket,
/// [`crate::connect_password_ticket`]). Any other name (unknown, disabled,
/// or a login with no pending change) is never accepted: it costs the same
/// argon2 work and counts as one failed attempt, exactly like a wrong
/// password, so neither the answer nor the lockout counter tells anything
/// about the password or the login.
pub fn check_and_record_must_change(username: &str, password: &str, ip: Option<&str>) -> LoginOutcome {
    check_gated(username, password, ip, must_change_password(username), None).outcome
}

/// The account key `username` is counted under at the Connect door.
pub fn signin_account_key(username: &str) -> String {
    lockout_key(username)
}

fn check_gated(username: &str, password: &str, ip: Option<&str>, eligible: bool, known_for: Option<&str>) -> Checked {
    use crate::signin_guard::{self as guard, Attempt, Door};
    let account = lockout_key(username);
    let client = guard::client_key(ip);
    let attempt = Attempt {
        door: Door::Connect,
        account: &account,
        // Audit only: the ledger counts an unknown name like a real one.
        known_account: role_for_user(username).is_some(),
        client: &client,
        known_device: known_for.is_some_and(|k| k == account),
    };
    let pending = match guard::gate(&attempt) {
        Ok(p) => p,
        Err(r) => return Checked { outcome: LoginOutcome::LockedOut, retry_after_secs: Some(r.retry_after_secs) },
    };
    // Not locked: the real (slow) verify, outside every lock. An
    // ineligible name still pays for the verify, then fails.
    let ok = verify(username, password) && eligible;
    let failure = pending.finish(&attempt, ok);
    if ok {
        Checked { outcome: LoginOutcome::Ok, retry_after_secs: None }
    } else {
        Checked {
            outcome: LoginOutcome::BadCreds,
            retry_after_secs: failure.and_then(|f| f.refused_now).map(|r| r.retry_after_secs),
        }
    }
}

/// Result of a self-service password change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangePasswordOutcome {
    /// Password changed; all of the user's sessions were revoked.
    Ok,
    /// Current password was wrong (routed through the lockout gate). The
    /// caller holds a live session or ticket for this login, so saying so
    /// tells nobody anything new.
    BadCurrent,
    /// The login is locked (before this attempt, or by this wrong guess):
    /// seconds until it may try again.
    Locked { retry_after_secs: i64 },
    /// The new password is the current one (a temporary password kept as
    /// the new one included).
    Unchanged,
    /// New password failed the policy. Carries the human-readable first
    /// unmet requirement (K2SO #620) so the portal can surface it.
    WeakNew(String),
    /// The login's password is fixed (M3): only the owner or an Admin
    /// resets it.
    Fixed,
}

/// Self-service password change for an authenticated connect-user.
/// Verifies `current` THROUGH the lockout gate (so a self-service form
/// can't be used to brute-force the current password), validates the new
/// password against the stored policy (K2SO #620), then [`set_password`]
/// (which re-hashes AND revokes every live session for the user, forcing a
/// re-login everywhere).
pub fn change_password(username: &str, current: &str, new: &str) -> ChangePasswordOutcome {
    if is_fixed_password(username) {
        return ChangePasswordOutcome::Fixed;
    }
    match check_and_record(username, current) {
        LoginOutcome::Ok => {}
        LoginOutcome::LockedOut => {
            return ChangePasswordOutcome::Locked {
                retry_after_secs: lock_retry_after_secs(username).unwrap_or(LOCKOUT_DURATION_MINUTES * 60),
            }
        }
        LoginOutcome::BadCreds => {
            // The wrong guess that reaches the threshold locks the login:
            // say so now, not on the next try.
            return match lock_retry_after_secs(username) {
                Some(retry_after_secs) => ChangePasswordOutcome::Locked { retry_after_secs },
                None => ChangePasswordOutcome::BadCurrent,
            };
        }
    }
    // The same password again (a temporary password kept) is no change.
    if new == current {
        return ChangePasswordOutcome::Unchanged;
    }
    // Enforce the stored policy (replaces the old hardcoded >= 8 check).
    if let Err(msg) = validate_password(new, &get_policy()) {
        return ChangePasswordOutcome::WeakNew(msg);
    }
    // set_password re-hashes and revokes ALL of this user's sessions
    // (including the one that authorized this call) → forced re-login.
    match set_password(username, new) {
        Ok(()) => ChangePasswordOutcome::Ok,
        // The user was resolved from a live session, so the account
        // exists; a failure here is an unexpected store error. Treat as a
        // generic bad-current rather than leaking internals.
        Err(_) => ChangePasswordOutcome::BadCurrent,
    }
}

/// Clear every lock and count of `username` ([`crate::signin_guard`]:
/// each of its (login, client) pairs and its all-address count; plus any
/// entry an older daemon left in the session store). Keyed by the
/// normalized username, the key `check_and_record`/`is_locked` use. Does
/// not create a connect-user. `Ok((key, true))` when anything was stored,
/// a partial count included. `Err` when a store cannot be read or
/// written. Callers that only need the side effect (`set_password`)
/// ignore the result.
pub fn clear_lockout(username: &str) -> Result<(String, bool), String> {
    let key = lockout_key(username);
    let guard = crate::signin_guard::clear_account(crate::signin_guard::Door::Connect, &key)?;
    // Entries an older daemon wrote (the per-username key and a Voice &
    // Chat only login's per-address keys).
    let prefix = format!("{key}|");
    let legacy = update_sessions(|store| {
        let before = store.locks.len();
        store.locks.retain(|k, _| k != &key && !k.starts_with(&prefix));
        Ok(store.locks.len() != before)
    })?;
    Ok((key, guard || legacy))
}

/// Failed attempts for `username` inside the window still counting toward
/// a lock, summed over its clients (0 when none; a success clears its own
/// client's, a lock clears the count it set). Read-only. Lets the login
/// gate tests prove that a blocked tunnel attempt never touched the
/// counter. The all-address count is [`crate::signin_guard::account_count`].
pub fn lockout_failed_count(username: &str) -> u32 {
    crate::signin_guard::pairs_count(crate::signin_guard::Door::Connect, &lockout_key(username)) as u32
}

/// Seconds until `username` may try again with no client address (the
/// key a check with no address uses), at least 1; `None` when it may try
/// now. Read-only.
pub fn lock_retry_after_secs(username: &str) -> Option<i64> {
    lock_retry_after_secs_from(username, None)
}

/// [`lock_retry_after_secs`] for a client at `ip`, as
/// [`check_and_record_from`] keys it.
pub fn lock_retry_after_secs_from(username: &str, ip: Option<&str>) -> Option<i64> {
    let client = crate::signin_guard::client_key(ip);
    crate::signin_guard::peek(crate::signin_guard::Door::Connect, &lockout_key(username), &client, false)
        .map(|r| r.retry_after_secs)
}

/// Whether `username` has any live lock (for everyone, or from any one
/// client). Read-only; used by callers that want to surface a hint
/// without attempting a verify, and by the users list.
pub fn is_locked(username: &str) -> bool {
    crate::signin_guard::account_lock_secs(crate::signin_guard::Door::Connect, &lockout_key(username)).is_some()
}

// ─────────────────────────────────────────────────────────────────────
// Sessions (persisted, digest-only — K2 Connect #4)
// ─────────────────────────────────────────────────────────────────────

/// Generate a 32-byte (256-bit) random token, hex-encoded.
fn new_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let mut s = String::with_capacity(64);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Issue a new session token for an authenticated `username`. Default
/// [`SESSION_TTL_DAYS`] expiry. The caller is responsible for having already verified
/// credentials. The token is returned to the caller (the ONLY place the
/// raw token exists); only `SHA-256(token)` plus the user's CURRENT
/// `token_epoch` is persisted to `connect-sessions.json` (0600).
pub fn create_session(username: &str) -> String {
    create_session_for(username, None)
}

/// [`create_session`], marked with the brand id of another brand's app
/// when `other_app` is `Some` (cross-brand sign-in, 0.46.20).
pub fn create_session_for(username: &str, other_app: Option<&str>) -> String {
    let token = new_token();
    let digest = token_digest(&token);
    // Stamp the record with the user's CURRENT epoch so a later revoke
    // (epoch bump) invalidates it. A missing user (shouldn't happen — the
    // caller just authenticated) stamps epoch 0; `validate_session` will
    // re-resolve the live epoch and reject a mismatch.
    let epoch = user_auth_state(username).map(|(_, e)| e).unwrap_or(0);
    let now = Utc::now();
    let record = SessionRecord {
        version: SESSION_RECORD_VERSION,
        username: username.to_string(),
        token_digest: digest,
        created_at: now,
        expires_at: now + Duration::days(SESSION_TTL_DAYS),
        token_epoch: epoch,
        created_ip: None,
        user_agent: None,
        session_id: uuid::Uuid::new_v4().to_string(),
        device: None,
        other_app: other_app.map(str::to_string),
    };
    // Persist. A write failure is logged but we STILL return the token so
    // the just-authenticated user isn't dead in the water; the worst case
    // is the session not surviving a restart (the pre-#4 behavior).
    let _ = update_sessions(|store| {
        store.sessions.push(record);
        Ok(())
    });
    token
}

/// Validate a session token. Returns the owning username iff the session:
///   1. exists (its `SHA-256(token)` digest matches a stored record, via a
///      constant-time compare), AND
///   2. hasn't expired, AND
///   3. its owning user still EXISTS and is `!disabled`, AND
///   4. the record's `token_epoch` == the user's CURRENT `token_epoch`.
///
/// Any failure of (3) or (4) — a disabled/removed/role-changed/
/// password-changed user, including one whose account changed while the
/// daemon was DOWN — rejects the token AND deletes the now-invalid record
/// from disk (the boot-race fix, #4/#47). Expired records are reaped too.
///
/// The digest compare is constant-time (`subtle::ConstantTimeEq`) so a
/// timing side-channel can't be used to recover a valid digest byte by
/// byte. We can't index records by the presented token (we only store
/// digests), so we scan + compare each digest in constant time.
pub fn validate_session(token: &str) -> Option<String> {
    validate_session_record(token).map(|v| v.username)
}

/// What [`validate_session_record`] learned about a live session.
struct ValidSession {
    username: String,
    session_id: String,
    device: Option<DeviceBinding>,
    /// The account's role, from the same user-store read that checked the
    /// session (security review L6: never a second read).
    role: Role,
}

/// [`validate_session`] that also returns the record's id and device
/// binding. A device session ([`create_device_session`]) slides here: when
/// less than `DEVICE_SESSION_TTL_DAYS - 1 day` is left, its expiry moves to
/// now + [`DEVICE_SESSION_TTL_DAYS`] (so the file is rewritten at most about
/// once a day per phone, never on every request).
fn validate_session_record(token: &str) -> Option<ValidSession> {
    match lookup_session(token) {
        // A login with a reserved name (made before 0.46.6) is nobody: its
        // name would read as the owner token or an agent (fail closed).
        Lookup::Live(v) if is_reserved_username(&v.username) => None,
        Lookup::Live(v) => Some(v),
        Lookup::DeviceEnded | Lookup::Unknown => None,
    }
}

/// The reserved name of a live session `token`'s login, when its name is
/// reserved ([`is_reserved_username`]): [`validate_session`] refuses such a
/// session; this lets the route layer tell it from "no session at all", so
/// it never falls back to the owner token's author for it.
pub fn reserved_login_session(token: &str) -> Option<String> {
    match lookup_session(token) {
        Lookup::Live(v) if is_reserved_username(&v.username) => Some(v.username),
        _ => None,
    }
}

/// One locked pass over the session store for `token`.
enum Lookup {
    Live(ValidSession),
    /// No live record, and the token was a device session that ended
    /// (its tombstone, or its record found invalid and removed just now).
    DeviceEnded,
    Unknown,
}

/// [`validate_session_record`] plus the ended-device check, in the SAME
/// `update_sessions` pass (review L3: no second load of the session file
/// for a token that is not a device token).
fn lookup_session(token: &str) -> Lookup {
    if token.is_empty() {
        return Lookup::Unknown;
    }
    let presented = token_digest(token);
    let presented_bytes = presented.as_bytes();

    // Load current account state lazily (only for the matched record's
    // user) so a missing/disabled/epoch-bumped user is rejected. Done
    // inside the update so the disk delete of an invalid record is atomic
    // with the validity decision.
    let result = update_sessions_because(PushReason::SessionEnded, |store, why| {
        let now = Utc::now();
        // Find the record whose digest matches, in constant time across
        // ALL records (don't early-return on the first mismatch — that
        // would leak a timing signal; the record count is small).
        let mut matched_idx: Option<usize> = None;
        for (i, rec) in store.sessions.iter().enumerate() {
            let eq: bool = rec
                .token_digest
                .as_bytes()
                .ct_eq(presented_bytes)
                .into();
            if eq {
                matched_idx = Some(i);
            }
        }
        let Some(idx) = matched_idx else {
            let mut ended = false;
            for e in &store.ended_devices {
                let eq: bool = e.digest.as_bytes().ct_eq(presented_bytes).into();
                ended |= eq;
            }
            return Ok(if ended { Lookup::DeviceEnded } else { Lookup::Unknown });
        };
        let was_device = store.sessions[idx].device.is_some();
        let gone = if was_device { Lookup::DeviceEnded } else { Lookup::Unknown };

        // Expired? Reap + reject.
        if store.sessions[idx].expires_at <= now {
            let reason = expiry_reason(&store.sessions[idx]);
            store.end_at(idx, reason);
            *why = PushReason::SessionExpired;
            return Ok(gone);
        }

        let username = store.sessions[idx].username.clone();
        let record_epoch = store.sessions[idx].token_epoch;

        // Re-assert account state on EVERY call. A user who was removed
        // (None), disabled, or whose epoch advanced (password/role/disable
        // change, or an explicit logout-everywhere) — EVEN while the daemon
        // was down — is rejected and the stale record deleted.
        let state = user_auth_state_role(&username);
        match state {
            Some((disabled, current_epoch, role)) if !disabled && current_epoch == record_epoch => {
                let rec = &mut store.sessions[idx];
                if rec.device.is_some() {
                    let full = device_expiry(rec.created_at, now);
                    if rec.expires_at < full - Duration::days(1) {
                        rec.expires_at = full;
                    }
                }
                Ok(Lookup::Live(ValidSession {
                    username,
                    session_id: rec.session_id.clone(),
                    device: rec.device.clone(),
                    role,
                }))
            }
            _ => {
                // Normally the end site (password change, disable, removal…)
                // already ended the record with its own reason; this is the
                // boot-race backstop, which can only tell these apart. An
                // unreadable store says nothing about the account: unknown.
                let reason = match state {
                    None if store_unreadable() => EndReason::Unknown,
                    None => EndReason::Removed,
                    Some((true, _, _)) => EndReason::Disabled,
                    Some(_) => EndReason::Revoked,
                };
                store.end_at(idx, reason);
                *why = PushReason::Revoked;
                Ok(gone)
            }
        }
    });
    result.unwrap_or(Lookup::Unknown)
}

// ─────────────────────────────────────────────────────────────────────
// Companion device sign-in (phone-web-off)
// ─────────────────────────────────────────────────────────────────────
//
// "Web access off" (`webClientEnabled=false`) shuts the browser door, but
// the Companion phone app signs in through the same public door
// (`<label>.app.k2.dev`, where the edge stamps `X-K2-Client: web`). No
// header can tell a phone from a browser, so the phone is recognised by a
// credential only it holds: a **device session**, a Connect session bound
// to one phone install. It is minted only by redeeming a one-time pairing
// code (`crate::connect_device_pairing`); the code itself is minted only by
// the owner token or by a login on a non-browser request. A password login
// never yields one.

/// A device session stays valid this many days after its last use.
pub const DEVICE_SESSION_TTL_DAYS: i64 = 30;
/// Security review F1: however much it is used, a device session ends this
/// many days after it was paired (sliding stops; the phone re-pairs and
/// gets `device_session_ended` until it does).
pub const DEVICE_SESSION_MAX_DAYS: i64 = 180;
/// Ended device-session tombstones are kept this long (the longest a
/// device token can have existed).
pub const ENDED_DEVICE_KEEP_DAYS: i64 = DEVICE_SESSION_MAX_DAYS;
/// At most this many tombstones (oldest dropped first).
pub const MAX_ENDED_DEVICES: usize = 4096;

/// A device session's expiry when used at `now`: 30 days on, never past
/// 180 days from pairing.
fn device_expiry(created_at: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
    (now + Duration::days(DEVICE_SESSION_TTL_DAYS)).min(created_at + Duration::days(DEVICE_SESSION_MAX_DAYS))
}

/// True when `token` has the shape of a Connect session token (64 lower
/// hex). Callers use it to skip the session store for anything else (owner
/// tokens of another shape, passports, App passes, garbage), security
/// review F6.
pub fn looks_like_session_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What a presented token is to the session store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenState {
    /// A live Connect session (device or not).
    Live,
    /// A device session that ended: revoked, signed out, expired (30 days
    /// unused or 180 days since pairing), replaced by a re-pair, or ended
    /// with its login's sessions (password change, disable, kick, removal).
    DeviceEnded,
    /// Anything else (unknown, a password login's ended session, not a
    /// session token at all).
    Unknown,
}

/// Classify `token`. Validating a present-but-invalid record removes it
/// (and tombstones it when it was a device session), so a lapsed phone gets
/// [`TokenState::DeviceEnded`] on its very first request after it lapsed.
pub fn token_state(token: &str) -> TokenState {
    if !looks_like_session_token(token) {
        return TokenState::Unknown;
    }
    match lookup_session(token) {
        Lookup::Live(_) => TokenState::Live,
        Lookup::DeviceEnded => TokenState::DeviceEnded,
        Lookup::Unknown => TokenState::Unknown,
    }
}
/// Live device sessions per person; pairing another phone past this ends
/// the least recently used one.
pub const MAX_DEVICE_SESSIONS_PER_USER: usize = 20;

/// One live device session, for its person and the owner. Never a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSessionView {
    /// The session's id (what revoke takes).
    pub id: String,
    pub username: String,
    /// The install id the phone sent when it paired.
    pub device_id: String,
    pub name: String,
    pub created_at: String,
    /// When it ends unless the phone uses it again.
    pub expires_at: String,
    /// When it ends however much it is used (180 days from pairing).
    pub max_expires_at: String,
    /// Who made the pairing code (`owner-token` / `user:<name>`).
    pub paired_by: Option<String>,
    /// 0.46.20: paired with a person's own check (the login's own pairing,
    /// or the owner token after this computer's own user check). `false`:
    /// Home chat, calls and remote desktop refuse this phone until it is
    /// paired again from the person's own sign-in, or the owner keeps it.
    pub paired_with_presence: bool,
    /// 0.46.20: kept automatically at the update (the owner's own phone
    /// paired from the owner token before the check existed).
    pub grandfathered: bool,
    /// About when the phone last used its sign-in (its sliding expiry less
    /// [`DEVICE_SESSION_TTL_DAYS`]; the expiry moves at most once a day, so
    /// this is within a day).
    pub last_used_at: String,
}

/// The current `token_epoch` of an existing, enabled user; `None` when the
/// user is missing or disabled. A pairing code stamps it so a password
/// change, role change or disable between mint and redeem voids the code.
pub fn live_user_epoch(username: &str) -> Option<u64> {
    match user_auth_state(username) {
        Some((false, epoch)) => Some(epoch),
        _ => None,
    }
}

/// Mint a device session for `username` bound to the phone install
/// `device_id` (validated by the caller). Re-pairing the same install
/// replaces its old session; a person past [`MAX_DEVICE_SESSIONS_PER_USER`]
/// loses the least recently used one. `expected_epoch` (stamped on the
/// pairing code) must still be the user's epoch. Unlike [`create_session`],
/// a store write failure is an error: a phone credential that would not
/// survive a restart is not handed out. `with_presence`: the code was made
/// with a person's own check ([`DeviceSessionView::paired_with_presence`]).
pub fn create_device_session(
    username: &str,
    expected_epoch: u64,
    device_id: &str,
    device_name: &str,
    paired_by: &str,
    with_presence: bool,
) -> Result<String, String> {
    create_device_session_from(username, expected_epoch, device_id, device_name, paired_by, &PairedFrom { with_presence, other_app: None })
}

/// What a device session keeps from how its pairing code was made: one
/// options value for [`create_device_session_from`] and
/// `connect_device_pairing::mint_from`, so both facts ride one path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairedFrom {
    /// Made with a person's own check (the login's password again, or this
    /// computer's own user check for the owner token):
    /// [`DeviceSessionView::paired_with_presence`].
    pub with_presence: bool,
    /// Cross-brand sign-in (0.46.20): the brand id of another brand's app
    /// whose session made the code. The phone's session is marked the same,
    /// so turning the switch off ends it ([`revoke_other_app_sessions`]).
    pub other_app: Option<String>,
}

/// [`create_device_session`] with everything [`PairedFrom`] carries.
pub fn create_device_session_from(
    username: &str,
    expected_epoch: u64,
    device_id: &str,
    device_name: &str,
    paired_by: &str,
    from: &PairedFrom,
) -> Result<String, String> {
    let with_presence = from.with_presence;
    let username = normalize_username(username)?;
    match live_user_epoch(&username) {
        Some(epoch) if epoch == expected_epoch => {}
        _ => return Err("that login changed or ended since the pairing code was made".to_string()),
    }
    let token = new_token();
    let now = Utc::now();
    let record = SessionRecord {
        version: SESSION_RECORD_VERSION,
        username: username.clone(),
        token_digest: token_digest(&token),
        created_at: now,
        expires_at: device_expiry(now, now),
        token_epoch: expected_epoch,
        created_ip: None,
        user_agent: None,
        session_id: uuid::Uuid::new_v4().to_string(),
        device: Some(DeviceBinding {
            id: device_id.to_string(),
            name: device_name.to_string(),
            paired_by: Some(paired_by.to_string()),
            paired_with_presence: with_presence,
            grandfathered: false,
        }),
        other_app: from.other_app.clone(),
    };
    let ended = update_sessions(|store| {
        let mut ended = Vec::new();
        store.sessions.retain(|s| {
            let same = s.username == username && s.device.as_ref().is_some_and(|d| d.id == device_id);
            if same {
                ended.push(s.token_digest.clone());
            }
            !same
        });
        for d in &ended {
            store.mark_ended(d, EndReason::Repaired);
        }
        loop {
            let oldest = store
                .sessions
                .iter()
                .enumerate()
                .filter(|(_, s)| s.username == username && s.device.is_some())
                .map(|(i, s)| (i, s.expires_at))
                .collect::<Vec<_>>();
            if oldest.len() < MAX_DEVICE_SESSIONS_PER_USER {
                break;
            }
            let Some(&(idx, _)) = oldest.iter().min_by_key(|(_, e)| *e) else { break };
            ended.push(store.end_at(idx, EndReason::Evicted).token_digest);
        }
        store.sessions.push(record);
        Ok(ended)
    })?;
    logins_ended(&ended, (!ended.is_empty()).then(|| ended_person(&username, None)));
    Ok(token)
}

/// A device session minted by a password sign-in (0.47.1, login-as-device-v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginDevice {
    pub token: String,
    pub username: String,
    /// The device session's id (what revoke takes).
    pub session_id: String,
}

/// 0.47.1 (login-as-device-v1): `POST /cli/auth/login` with `device` mints the
/// same device session a pairing code's redeem does
/// ([`create_device_session_from`]): the same install id ends its earlier
/// session (`repaired`), and it counts toward
/// [`MAX_DEVICE_SESSIONS_PER_USER`] (`evicted`). The caller has just checked
/// the password, so it is the person's own sign-in: `paired_by` is
/// `user:<login>` with the person's own check, and the owner never has to
/// Keep it. `device_id` and `device_name` are already validated.
pub fn create_login_device_session(
    username: &str,
    device_id: &str,
    device_name: &str,
    other_app: Option<&str>,
) -> Result<LoginDevice, String> {
    let username = normalize_username(username)?;
    let epoch = live_user_epoch(&username).ok_or_else(|| format!("the login '{username}' is gone or turned off"))?;
    let from = PairedFrom { with_presence: true, other_app: other_app.map(str::to_string) };
    let token = create_device_session_from(&username, epoch, device_id, device_name, &format!("user:{username}"), &from)?;
    match validate_device_session(&token) {
        Some((username, session_id)) => Ok(LoginDevice { token, username, session_id }),
        None => Err("the new device session did not validate".to_string()),
    }
}

/// The live device session `token` names: `(username, session id)`.
/// `None` for an unknown, expired or ended token and for every non-device
/// credential (a password login's session, the owner token, an App pass).
/// Slides the session like any validate.
pub fn validate_device_session(token: &str) -> Option<(String, String)> {
    let v = validate_session_record(token)?;
    v.device.map(|_| (v.username, v.session_id))
}

/// Whether a phone must pair again before Home chat, calls and remote
/// desktop serve it. 0.46.20 said yes for a phone paired from the owner
/// token without a person's own check; 0.47.0 goes back to 0.46.19:
/// every paired phone works, so this is always `false`.
/// The pairing's own record still says how it was made
/// (`paired_with_presence`, for the review list).
pub fn device_session_needs_own_pairing(_token: &str) -> bool {
    false
}

/// What [`review_owner_token_phones`] did: `None` when it had run on this
/// store before (it runs once).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerPhoneReview {
    /// Session ids kept automatically: the owner's own linked logins'.
    pub grandfathered: Vec<String>,
    /// Session ids left needing the owner's Keep or a new pairing.
    pub unchecked: Vec<String>,
}

/// 0.46.20, once per session store (the first start of this version): a
/// phone paired from the owner token before the check existed (no marker)
/// is kept working when its login is one of `owner_logins` (the Owner or
/// Admin logins the owner linked to themselves, `ownerAccounts`, read by
/// the caller now); every other such phone stays unchecked until the owner
/// keeps it ([`keep_device_session`]) or the person pairs again. `None`:
/// it ran before, nothing changed (a login linked later never grandfathers
/// an old phone).
pub fn review_owner_token_phones(owner_logins: &[String]) -> Result<Option<OwnerPhoneReview>, String> {
    let owners: Vec<String> = owner_logins.iter().filter_map(|l| normalize_username(l).ok()).collect();
    update_sessions(|store| {
        if store.owner_phones_reviewed {
            return Ok(None);
        }
        store.owner_phones_reviewed = true;
        let mut out = OwnerPhoneReview::default();
        for rec in store.sessions.iter_mut() {
            let Some(dev) = rec.device.as_mut() else { continue };
            if dev.with_presence() {
                continue;
            }
            if owners.contains(&rec.username) && dev.paired_by.as_deref() == Some("owner-token") {
                dev.grandfathered = true;
                out.grandfathered.push(rec.session_id.clone());
            } else {
                out.unchecked.push(rec.session_id.clone());
            }
        }
        Ok(Some(out))
    })
}

/// 0.46.20: the owner keeps one phone that was paired from the owner token
/// without the check (the route ran this computer's own user check first):
/// it may use Home chat, calls and remote desktop again. Returns the
/// phone's login, or `None` when no live device session has that id.
pub fn keep_device_session(id: &str) -> Result<Option<String>, String> {
    let id = id.trim();
    if id.is_empty() {
        return Ok(None);
    }
    update_sessions(|store| {
        let Some(rec) = store.sessions.iter_mut().find(|s| s.device.is_some() && s.session_id == id) else {
            return Ok(None);
        };
        if let Some(dev) = rec.device.as_mut() {
            dev.paired_with_presence = true;
        }
        Ok(Some(rec.username.clone()))
    })
}

/// 0.46.20: a phone on the owner's review list: kept automatically at the
/// update (`grandfathered`), or still waiting for the owner's Keep or a new
/// pairing. Removing one with the owner token takes the owner's own check.
pub fn device_session_in_review(id: &str) -> bool {
    let Ok(store) = load_sessions() else { return false };
    store
        .sessions
        .iter()
        .any(|s| s.session_id == id && s.device.as_ref().is_some_and(|d| d.grandfathered || !d.with_presence()))
}

/// [`device_session_needs_own_pairing`] for a session named by its chat-pass
/// sid (`cu_…`, [`session_sid`]): a push registration keeps the sid, never
/// the token. `false` for a sid no live device session has (a password
/// login's, a registration from the owner token, an ended phone).
pub fn device_sid_needs_own_pairing(_sid: &str) -> bool {
    false
}

/// [`validate_device_session`] with the phone's install id, for audit
/// lines that name the device (Gardens on the phone, GP-A22):
/// `(username, session id, device id)`.
pub fn validate_device_session_device(token: &str) -> Option<(String, String, String)> {
    let v = validate_session_record(token)?;
    v.device.map(|d| (v.username, v.session_id, d.id))
}

/// How a live login session signed in, for the card answer record
/// (prd-permission-card-tiers-v1 §7.3 `auth_method`, `session_minted_by`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAuth {
    pub username: String,
    pub role: Role,
    /// A paired phone's device session (else a password login).
    pub device: bool,
    /// For a device session: who made its pairing code (`owner-token` or
    /// `user:<name>`; `None` on records written before the field).
    pub paired_by: Option<String>,
}

/// [`SessionAuth`] for a live session `token`; `None` for anything else.
pub fn session_auth(token: &str) -> Option<SessionAuth> {
    let v = validate_session_record(token)?;
    Some(SessionAuth {
        username: v.username,
        role: v.role,
        device: v.device.is_some(),
        paired_by: v.device.and_then(|d| d.paired_by),
    })
}

/// The session id of a live session `token` (device or not).
pub fn live_session_id(token: &str) -> Option<String> {
    validate_session_record(token).map(|v| v.session_id)
}

/// Live device sessions: one person's (`Some(username)`) or everyone's.
/// Read-only; a record whose user is gone, disabled or on another epoch is
/// not live and is left out.
pub fn device_sessions(username: Option<&str>) -> Result<Vec<DeviceSessionView>, String> {
    let want = match username {
        Some(u) => Some(normalize_username(u)?),
        None => None,
    };
    let store = load_sessions()?;
    let now = Utc::now();
    let mut states: HashMap<String, Option<(bool, u64)>> = HashMap::new();
    let mut out = Vec::new();
    for rec in &store.sessions {
        let Some(dev) = rec.device.as_ref() else { continue };
        if rec.expires_at <= now || want.as_ref().is_some_and(|w| *w != rec.username) {
            continue;
        }
        let state = states
            .entry(rec.username.clone())
            .or_insert_with(|| user_auth_state(&rec.username));
        if !matches!(state, Some((false, e)) if *e == rec.token_epoch) {
            continue;
        }
        out.push(DeviceSessionView {
            id: rec.session_id.clone(),
            username: rec.username.clone(),
            device_id: dev.id.clone(),
            name: dev.name.clone(),
            created_at: rec.created_at.to_rfc3339(),
            expires_at: rec.expires_at.to_rfc3339(),
            max_expires_at: (rec.created_at + Duration::days(DEVICE_SESSION_MAX_DAYS)).to_rfc3339(),
            paired_by: dev.paired_by.clone(),
            paired_with_presence: dev.with_presence(),
            grandfathered: dev.grandfathered,
            last_used_at: (rec.expires_at - Duration::days(DEVICE_SESSION_TTL_DAYS)).max(rec.created_at).to_rfc3339(),
        });
    }
    out.sort_by(|a, b| a.username.cmp(&b.username).then(a.created_at.cmp(&b.created_at)));
    Ok(out)
}

/// End one device session by its id. `only_user`: `Some(name)` ends it
/// only when it belongs to that person (a login ending its own phone);
/// `None` ends anyone's (the owner). Returns the person's username when a
/// session ended, `None` when there is no such device session (or it is
/// someone else's).
pub fn revoke_device_session(id: &str, only_user: Option<&str>) -> Result<Option<String>, String> {
    revoke_device_session_because(id, only_user, EndReason::Revoked)
}

/// [`revoke_device_session`] that records `reason` as why it ended.
fn revoke_device_session_because(id: &str, only_user: Option<&str>, reason: EndReason) -> Result<Option<String>, String> {
    let id = id.trim();
    if id.is_empty() {
        return Ok(None);
    }
    let only = match only_user {
        Some(u) => Some(normalize_username(u)?),
        None => None,
    };
    let removed = update_sessions_because(PushReason::Revoked, |store, _| {
        let pos = store.sessions.iter().position(|s| {
            s.device.is_some() && s.session_id == id && only.as_ref().is_none_or(|u| *u == s.username)
        });
        Ok(pos.map(|i| store.end_at(i, reason)))
    })?;
    Ok(removed.map(|rec| {
        logins_ended(std::slice::from_ref(&rec.token_digest), Some(ended_person(&rec.username, None)));
        rec.username
    }))
}

/// Revoke every persisted session belonging to `username`. Called on
/// remove, disable, password rotation, role change, and kick (presence
/// S3) so a stale token can't outlive the account change. Deletes from
/// the PERSISTENT store atomically (the durable half of revocation; the
/// `token_epoch` bump is the restart-surviving backstop in case this
/// delete is ever raced). Returns how many records were deleted (the
/// kick route reports it as `revokedSessions`).
///
/// Every record means every kind: password sessions AND device sessions
/// (paired phones and phones signed in with a password, login-as-device-v1)
/// live in the same list and all end here, each with the caller's reason.
/// So an owner's password reset, a disable, a non-live role change and the
/// Viewer migration end a phone that signed in with the old password too.
pub fn revoke_user_sessions(username: &str) -> usize {
    revoke_user_sessions_because(username, EndReason::Revoked)
}

/// [`revoke_user_sessions`] that records `reason` as why they ended (0.47.1,
/// session-end-reason-v1).
pub fn revoke_user_sessions_because(username: &str, reason: EndReason) -> usize {
    revoke_user_sessions_of(username, None, reason)
}

/// [`revoke_user_sessions_because`] with the account's id when the caller
/// knows it (a removed account's row is already gone).
fn revoke_user_sessions_of(username: &str, user_id: Option<String>, reason: EndReason) -> usize {
    let target = normalize_username(username).unwrap_or_else(|_| username.to_string());
    let removed: Vec<String> = update_sessions_because(PushReason::Revoked, |store, _| {
        let mut gone = Vec::new();
        store.sessions.retain(|s| {
            if s.username == target {
                gone.push(s.token_digest.clone());
                false
            } else {
                true
            }
        });
        for d in &gone {
            store.mark_ended(d, reason);
        }
        Ok(gone)
    })
    .unwrap_or_default();
    // K8: every ended session's chat passes (`cu_…`) end in Sew too, and
    // the daemon drops the person's held chat sessions at once.
    let person = ended_person(&target, user_id);
    logins_ended(&removed, Some(person));
    removed.len()
}

/// End every session another brand's app opened through this server's
/// sign-in address (cross-brand sign-in, 0.46.20): the switch "Let other
/// K5-family apps sign in" was turned off. Returns how many ended. Other
/// sessions are untouched; nobody's epoch moves.
pub fn revoke_other_app_sessions() -> usize {
    let removed: Vec<String> = update_sessions_because(PushReason::Revoked, |store, _| {
        let mut gone = Vec::new();
        store.sessions.retain(|s| {
            if s.other_app.is_some() {
                gone.push(s.token_digest.clone());
                false
            } else {
                true
            }
        });
        Ok(gone)
    })
    .unwrap_or_default();
    logins_ended(&removed, None);
    removed.len()
}

/// The brand id another brand's app signed in with, for a stored session
/// `token`; `None` for every other session (and for no session).
pub fn session_other_app(token: &str) -> Option<String> {
    let digest = token_digest(token);
    let store = load_sessions().ok()?;
    store
        .sessions
        .iter()
        .find(|r| bool::from(r.token_digest.as_bytes().ct_eq(digest.as_bytes())))
        .and_then(|r| r.other_app.clone())
}

/// The chat-pass `sid` of a Connect session (Sew S28 §5, rev 134):
/// `cu_` + the first 32 hex of SHA-256(token) — the digest K2 already
/// stores, so it can be computed again at revoke time without the token.
/// Never a secret (a truncated hash of a 256-bit random token).
pub fn session_sid(token: &str) -> String {
    sid_from_digest(&token_digest(token))
}

fn sid_from_digest(digest: &str) -> String {
    format!("cu_{}", &digest[..digest.len().min(32)])
}

/// K8: queue `sew_session_revoke {k2_sid: cu_…}` for ended sessions. The
/// session file is JSON, not `skin.db`, so this follows the write (S28
/// §12) instead of sharing its transaction. Failures are logged, never
/// fatal to the logout.
fn queue_sew_revokes(digests: &[String]) {
    if digests.is_empty() {
        return;
    }
    let ops: Vec<crate::sew_revoke::SewSessionRevoke> = digests
        .iter()
        .map(|d| crate::sew_revoke::SewSessionRevoke::K2Sid(sid_from_digest(d)))
        .collect();
    if let Err(e) = crate::skin::enqueue_sew_revokes(&ops) {
        crate::log_debug!("[connect_users] WARN sew_session_revoke not queued: {e}");
    }
}

/// Login sessions that ended (a logout, a revoke, a phone re-paired or
/// unpaired) or a login that changed (removed, disabled, password set,
/// role changed, made Voice & Chat only): what the daemon's held chat
/// sessions must drop at once ([`set_logins_ended_hook`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginsEnded {
    /// The chat-pass sids (`cu_…`) of the sessions concerned.
    pub sids: Vec<String>,
    /// The person, when the change is theirs (not a single logout): their
    /// per-person held session goes too.
    pub person: Option<EndedPerson>,
}

/// Whose login ended or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedPerson {
    pub username: String,
    /// The account's stable id (`k2:connect:<id>`), when it has one.
    pub user_id: Option<String>,
}

/// The daemon's handler for [`LoginsEnded`].
pub type LoginsEndedHook = fn(&LoginsEnded);

static LOGINS_ENDED_HOOK: std::sync::RwLock<Option<LoginsEndedHook>> = std::sync::RwLock::new(None);

/// Install (or clear) the handler every login end and change calls, in
/// the same call (never on a later sweep).
pub fn set_logins_ended_hook(f: Option<LoginsEndedHook>) {
    *LOGINS_ENDED_HOOK.write().unwrap_or_else(|p| p.into_inner()) = f;
}

fn ended_person(username: &str, user_id: Option<String>) -> EndedPerson {
    let user_id = user_id.or_else(|| {
        let store = load_store().ok()?;
        store.users.iter().find(|u| u.username == username).map(|u| u.id.clone()).filter(|i| !i.is_empty())
    });
    EndedPerson { username: username.to_string(), user_id }
}

/// The token digests of `username`'s stored sessions (read-only).
fn user_session_digests(username: &str) -> Vec<String> {
    load_sessions().map(|s| s.sessions.iter().filter(|r| r.username == username).map(|r| r.token_digest.clone()).collect()).unwrap_or_default()
}

/// Every login end and change goes through here: Sew ends the ended
/// sessions' chat passes (K8), and the daemon's hook drops the held chat
/// sessions of those sessions and, for a person's change, the person's own.
fn logins_ended(digests: &[String], person: Option<EndedPerson>) {
    queue_sew_revokes(digests);
    if digests.is_empty() && person.is_none() {
        return;
    }
    let hook = *LOGINS_ENDED_HOOK.read().unwrap_or_else(|p| p.into_inner());
    if let Some(h) = hook {
        h(&LoginsEnded { sids: digests.iter().map(|d| sid_from_digest(d)).collect(), person });
    }
    // agent-access-signed-on-v1: a phone's approver keys go with its
    // pairing, its login and the login's Admin role.
    crate::approver_keys::prune_now();
}

/// Log out the single session identified by `token`: delete ITS persisted
/// record (a per-device logout). Returns the owning username when a record
/// was actually removed, else `None` (unknown/expired token). Does NOT bump
/// the epoch — "log out everywhere" is `revoke_user_sessions`/an epoch bump.
pub fn logout_session(token: &str) -> Option<String> {
    if token.is_empty() {
        return None;
    }
    let presented = token_digest(token);
    let presented_bytes = presented.as_bytes();
    let r = update_sessions_because(PushReason::Logout, |store, _| {
        let mut found: Option<(usize, String)> = None;
        for (i, rec) in store.sessions.iter().enumerate() {
            let eq: bool = rec.token_digest.as_bytes().ct_eq(presented_bytes).into();
            if eq {
                found = Some((i, rec.username.clone()));
            }
        }
        match found {
            Some((idx, username)) => {
                store.end_at(idx, EndReason::LoggedOut);
                Ok(Some(username))
            }
            None => Ok(None),
        }
    })
    .unwrap_or(None);
    if r.is_some() {
        // K8: this session's chat passes end in Sew too.
        logins_ended(&[presented], None);
    }
    r
}

/// Daemon-canonical reaper step: delete every persisted session whose hard
/// `expires_at` has passed. Returns the number reaped. Called by the
/// daemon's background session-reaper loop (independent of any client —
/// GH#22) so a headless daemon still evicts expired sessions. Idempotent.
pub fn reap_expired_sessions() -> usize {
    let now = Utc::now();
    update_sessions_because(PushReason::SessionExpired, |store, _| {
        let before = store.sessions.len();
        let mut gone = Vec::new();
        store.sessions.retain(|s| {
            let live = s.expires_at > now;
            if !live {
                gone.push((s.token_digest.clone(), expiry_reason(s)));
            }
            live
        });
        for (d, reason) in gone {
            store.mark_ended(&d, reason);
        }
        Ok(before - store.sessions.len())
    })
    .unwrap_or(0)
}

/// The default session lifetime in days — exposed so the route layer reads
/// the canonical TTL from core instead of duplicating the constant.
pub fn session_ttl_days() -> i64 {
    SESSION_TTL_DAYS
}

#[cfg(test)]
#[path = "connect_users_tests.rs"]
mod tests;

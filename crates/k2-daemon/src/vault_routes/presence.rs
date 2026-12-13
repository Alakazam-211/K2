//! This computer's own user check, for the steps that need a person at this
//! computer and not only a K2 token:
//!
//! - while no recovery key is confirmed: setting the first vault password,
//!   showing the recovery words, a vault backup, a box-move export of the
//!   vault, and adding a vault backup key;
//! - with the owner token: making a login an owner, setting a new password
//!   for any login (`/cli/users/set-role`, `/cli/users/set-password`;
//!   any login since 0.46.20), setting the person an agent acts for
//!   (`/cli/agent-principal/set`), changing the compliance settings
//!   (`/cli/compliance/settings`), and (0.46.20) pairing a phone for the
//!   owner's own linked login (`/cli/auth/device/pair-code`) and turning
//!   remote desktop on (`/cli/desktop/enable`).
//!
//! Each vault step takes a single-use token from `/cli/vault/confirm/finish`
//! with the step's action and its folder or key, minted only by one of
//! these checks:
//!
//! - **macOS**: LocalAuthentication (Touch ID or the Mac's login password),
//!   shown by the daemon on this Mac (`local-auth`).
//! - **Windows**: Windows Hello, else Windows' own credential prompt for the
//!   signed-in user (`windows-hello`, `vault::windows_presence`).
//! - **Linux** (a server, usually with no screen): the password of one of
//!   this server's owner Connect logins (`owner-login-password`). Owner
//!   logins are made or re-keyed with the owner token only after this
//!   check, so their passwords are ones a person chose. On a server with no
//!   owner login yet, the first one is made from a terminal outside K2
//!   (`terminal`, the vault socket's person check), for that change only.
//!   It refuses a background program; it is not a barrier against anyone
//!   with root on the server.
//! - **An owner Connect login** (any OS): that login's own password
//!   (`connect-password`).
//! - **The K5 Admin Agent steps only** (0.47.5), for the owner token on a
//!   computer with no check of its own (a Linux server, usually): also the
//!   password of the owner's own account, the Owner or Admin login linked
//!   as the owner (`ownerAccounts`, the first-run "Create your admin user"
//!   form makes and links it), with `owner-login-password`. Only the owner
//!   token links a login, and the person typed its password in that form.
//!
//! Admin logins, agents and the vault password are not checks here. With
//! no check available the step is refused (409 `vault_presence_required`).
//!
//! The owner-login changes run the check inline when this computer has its
//! own prompt (the K2 app needs nothing more), or take the same kind of
//! token (`k2 users`, and any Linux server).

use k2_vault::{Actor, HumanProof, LocalVault, Role, VaultError};
use serde_json::{json, Value};

use super::{confirm_identity, err};
use crate::vault::actor::{Channel, VaultCaller};
use crate::vault::request_peer;
use k2_core::brand::CLI_NAME;
use k2_core::cli_name;

/// Setting the vault password while none is set.
pub const PASSWORD_SET: &str = "vault-password-set";
/// Showing the recovery words while no recovery key is confirmed (the K2
/// app's Set up recovery key and `k2 vault recovery show-once`).
pub const RECOVERY_SETUP: &str = "recovery-setup";
/// Writing a vault backup while no recovery key is confirmed; `secretId` =
/// the backup's folder.
pub const BACKUP_EXPORT_INITIAL: &str = "backup-export-initial";
/// A box-move export while no recovery key is confirmed; `secretId` =
/// `export:<move key fingerprint>`.
pub const BOX_MOVE_EXPORT: &str = "box-move-export";
/// Adding a vault backup key while no recovery key is confirmed;
/// `secretId` = `add:<age1… recipient>`.
pub const BACKUP_KEY_ADD: &str = "backup-key-add";
/// With the owner token: making a login an owner (`role:<username>`),
/// setting a login's password (`password:<username>`), setting the person
/// an agent acts for (`principal:<workspace id>`; SOC 2 report card B-7,
/// `agent_principal`), making a password reset link for a login
/// (`reset-link:<username>`, 0.46.20), changing the compliance settings
/// (`compliance-setting:<key=value,...>`, the canonical change: see
/// [`compliance_setting_pairs`]; SOC 2 report card B-4), pairing a phone for
/// the owner's own linked login (`pair:<username>`, 0.46.20), or turning
/// remote desktop on (`desktop:console` / `desktop:virtual`, 0.46.20).
pub const OWNER_LOGIN: &str = "owner-login";
/// The `owner-login` binding kind of a compliance settings change.
pub const COMPLIANCE_SETTING: &str = "compliance-setting";
/// The compliance settings keys a change may name, in canonical order.
pub const COMPLIANCE_SETTING_KEYS: &[&str] = &["enabled", "osPatchDays", "retentionDays"];
/// The `secretId` kinds of an [`OWNER_LOGIN`] step besides
/// [`COMPLIANCE_SETTING`] (read on its own: see [`binding`]).
pub const OWNER_LOGIN_KINDS: &[&str] = &["role", "admin", "enable", "password", "reset-link", "principal", "pair", "desktop", "grant", "link", "keep", "remove"];
/// The desktops a `desktop:` step names (`k2_core::desktop` switch ids).
pub const DESKTOP_SWITCHES: &[&str] = &[k2_core::desktop::CONSOLE, k2_core::desktop::virtual_desktop::VIRTUAL];
/// Agent Isolation M2 B4: turning on a root-owned scope for every agent
/// session on this server (`k2 agent isolation layout on`); `secretId` =
/// [`ISOLATION_LAYOUT_BINDING`]. The owner token or an owner login.
pub const ISOLATION_LAYOUT: &str = "isolation-layout";
pub const ISOLATION_LAYOUT_BINDING: &str = "layout:on";
/// Agent Isolation kernel checks: turning them on or off
/// (`k2 agent isolation kernel on|off`); `secretId` =
/// [`KERNEL_CHECKS_BINDING`]. The owner token or an owner login. Its own
/// action and binding: a layout token never works for it.
pub const KERNEL_CHECKS: &str = "kernel-checks";
pub const KERNEL_CHECKS_BINDING: &str = "kernel-checks:change";
/// K5 Admin Agent (prd-k5-admin-agent-v3 C-9): one agent's switch, by the
/// owner token or an Owner login; `secretId` = `<workspace id>:on`,
/// `<workspace id>:on:<ticks>` or `<workspace id>:off`
/// (`crate::admin_agent::check::check_agent_binding`).
pub const ADMIN_AGENT: &str = "admin-agent";
/// The server's K5 Admin Agent switch (D-7): `secretId` = `beta-on` or
/// `beta-off`.
pub const ADMIN_AGENTS: &str = "admin-agents";
/// "Agents can use sudo without a password" (Settings → General,
/// `k2 server-login agents-nopasswd on`); `secretId` =
/// [`AGENTS_NOPASSWD_BINDING`]. The owner token or an owner login; only the
/// turning on (off never needs it). Its own action and binding.
pub const AGENTS_NOPASSWD: &str = "agents-nopasswd";
pub const AGENTS_NOPASSWD_BINDING: &str = "agents-nopasswd:on";

/// The vault's own steps (taken on the vault routes).
#[cfg_attr(not(test), allow(dead_code))]
pub const VAULT_STEPS: &[&str] = &[PASSWORD_SET, RECOVERY_SETUP, BACKUP_EXPORT_INITIAL, BOX_MOVE_EXPORT, BACKUP_KEY_ADD];
pub const ACTIONS: &[&str] = &[PASSWORD_SET, RECOVERY_SETUP, BACKUP_EXPORT_INITIAL, BOX_MOVE_EXPORT, BACKUP_KEY_ADD, OWNER_LOGIN, ISOLATION_LAYOUT, KERNEL_CHECKS, ADMIN_AGENT, ADMIN_AGENTS, AGENTS_NOPASSWD];

/// One of the K5 Admin Agent steps.
pub fn is_admin_action(action: &str) -> bool {
    action == ADMIN_AGENT || action == ADMIN_AGENTS
}

/// A K5 Admin Agent step the confirm routes take in this build: never
/// while the rules the switch needs are missing (they answer an unknown
/// action, as before).
pub fn admin_action_live(action: &str) -> bool {
    is_admin_action(action) && k2_core::admin_agent::prereqs::met()
}

/// The K5 Admin Agent steps refuse before anything while the rules the
/// switch needs aren't in this build (section 4.17 L-1).
fn admin_gate(action: &str) -> Result<(), VaultError> {
    if is_admin_action(action) && !k2_core::admin_agent::prereqs::met() {
        return Err(err(k2_core::admin_agent::codes::NOT_AVAILABLE, 409, k2_core::admin_agent::NOT_AVAILABLE_HINT));
    }
    Ok(())
}

/// The closing line of every admin-agent prompt (C-9.4).
pub const ADMIN_PROMPT_END: &str = " If you didn't just ask for this, choose Cancel.";

/// What an admin-agent step does, in plain words.
fn admin_reason(action: &str, s: &str) -> String {
    use k2_core::brand::PRODUCT_NAME;
    if action == ADMIN_AGENTS && s == crate::admin_agent::setup::SETUP_BINDING {
        // C-16: the Kessel sheet's line, as the Owner ticked it, in K5
        // Onboarding's approved words.
        return format!("let {} manage your other agents' permissions", k2_core::brand::SERVER_AGENT_NAME);
    }
    if action == ADMIN_AGENTS {
        return if s == crate::admin_agent::check::BETA_OFF {
            format!("turn off {PRODUCT_NAME} Admin Agents for this server")
        } else {
            format!("turn on {PRODUCT_NAME} Admin Agents for this server")
        };
    }
    let mut parts = s.splitn(3, ':');
    let (id, dir) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let name = k2_core::workspace_session_handles::workspace_address_name_shared(id).unwrap_or_else(|_| shown(id));
    if dir == "off" {
        format!("turn off {name}'s {PRODUCT_NAME} Admin Agent switch")
    } else {
        format!("make {name} a {PRODUCT_NAME} Admin Agent: it manages your other agents' permissions")
    }
}

pub const LOCAL_AUTH: &str = "local-auth";
pub const WINDOWS_HELLO: &str = "windows-hello";
pub const CONNECT_PASSWORD: &str = "connect-password";
pub const OWNER_LOGIN_PASSWORD: &str = "owner-login-password";
/// A terminal outside K2 on the vault socket: only for the first owner
/// login of a server that has no other check.
pub const TERMINAL: &str = "terminal";

pub const CODE: &str = "vault_presence_required";

pub fn is_action(action: &str) -> bool {
    ACTIONS.contains(&action)
}

/// A value from a request, safe to show in a prompt or a refusal.
fn shown(s: &str) -> String {
    s.chars().filter(|ch| !ch.is_control()).take(120).collect()
}

/// What the person approves, in plain words (the prompt's text): a verb
/// first (macOS shows "<app> is trying to <text>"), and a vault step names
/// the vault with the product's name.
pub fn reason(action: &str, secret: Option<&str>) -> String {
    const PN: &str = k2_core::brand::PRODUCT_NAME;
    let s = secret.map(shown).unwrap_or_default();
    match action {
        PASSWORD_SET => format!("set your first {PN} vault password"),
        RECOVERY_SETUP => format!("show your {PN} vault recovery words"),
        BACKUP_EXPORT_INITIAL if !s.is_empty() => format!("make a {PN} vault backup in {s}"),
        BACKUP_EXPORT_INITIAL => format!("make a {PN} vault backup"),
        BOX_MOVE_EXPORT => match s.strip_prefix("export:") {
            Some(fp) => format!("export your {PN} vault to another server (move key {fp})"),
            None => format!("export your {PN} vault to another server"),
        },
        BACKUP_KEY_ADD => match secret.and_then(|x| x.strip_prefix("add:")).and_then(|r| k2_vault::agefmt::Recipient::parse(r.trim()).ok()) {
            Some(r) => format!("add a {PN} vault backup key ({})", r.fingerprint()),
            None => format!("add a {PN} vault backup key"),
        },
        ISOLATION_LAYOUT => "turn on a root-owned scope for every agent session on this server".into(),
        KERNEL_CHECKS => "turn the kernel checks for agent sessions on or off on this server".into(),
        ADMIN_AGENT | ADMIN_AGENTS => admin_reason(action, &s),
        AGENTS_NOPASSWD => "let agents on this server use sudo without a password (full control of this server)".into(),
        _ => {
            if let Some(u) = s.strip_prefix("role:") {
                format!("make login {u} an owner of this server")
            } else if let Some(u) = s.strip_prefix("admin:") {
                format!("make login {u} an admin of this server")
            } else if let Some(u) = s.strip_prefix("enable:") {
                format!("turn the admin login {u} back on")
            } else if let Some(u) = s.strip_prefix("grant:") {
                format!("let login {u} watch this computer's screen")
            } else if let Some(u) = s.strip_prefix("link:") {
                format!("treat login {u} as you, the owner")
            } else if let Some(u) = s.strip_prefix("password:") {
                format!("set a new password for login {u}")
            } else if let Some(u) = s.strip_prefix("reset-link:") {
                format!("make a password reset link for login {u}")
            } else if let Some(ws) = s.strip_prefix("principal:") {
                format!("set the person agent {ws} acts for")
            } else if let Some(change) = s.strip_prefix("compliance-setting:") {
                format!("change the compliance settings: {change}")
            } else if let Some(u) = s.strip_prefix("pair:") {
                format!("pair a phone that signs in as your login {u}")
            } else if let Some(id) = s.strip_prefix("keep:") {
                format!("keep the paired phone {} for chat, calls and remote desktop", phone_label(id))
            } else if let Some(id) = s.strip_prefix("remove:") {
                format!("remove the paired phone {}", phone_label(id))
            } else if s == "desktop:virtual" {
                "turn on Remote desktop for this server's virtual desktops".into()
            } else if s.starts_with("desktop:") {
                "turn on Remote desktop: people you allow can watch and control this computer's screen".into()
            } else {
                "change an owner login".into()
            }
        }
    }
}

/// A paired phone as the prompt names it: "<name>" of <login>, else its id.
/// The name comes from the phone, so it is cut to [`PHONE_NAME_MAX`].
fn phone_label(id: &str) -> String {
    k2_core::connect_users::device_sessions(None)
        .ok()
        .and_then(|l| l.into_iter().find(|d| d.id == id))
        .map(|d| format!("\"{}\" of {}", cut(&shown(&d.name), PHONE_NAME_MAX), d.username))
        .unwrap_or_else(|| cut(&shown(id), PHONE_NAME_MAX))
}

/// How much of a phone's name (or id) a prompt shows (0.46.20).
pub const PHONE_NAME_MAX: usize = 40;
/// The longest prompt text this computer shows.
pub const PROMPT_MAX: usize = 240;

/// `s` cut to `max` characters, with "…" when it was longer.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The prompt's whole text: the step ([`reason`], a verb first, as macOS
/// shows "<app> is trying to <text>"; it names the vault itself, so there
/// is no "<product> vault: " head), and who asks where known.
pub fn prompt(action: &str, secret: Option<&str>) -> String {
    // 0.46.20: over TCP with the owner key nothing says which program
    // asked; say so, so a prompt the owner didn't start reads as one.
    let asker = match request_peer::asker() {
        Some(a) => format!(" (asked from {a})"),
        None if action == OWNER_LOGIN => ASKED_BY_OWNER_KEY.to_string(),
        None => String::new(),
    };
    if is_admin_action(action) {
        // C-9.4: it names the workspace and the direction and ends so; the
        // step is cut, never the asker or the closing line.
        return compose("", &reason(action, secret), &format!("{asker}.{ADMIN_PROMPT_END}"));
    }
    compose("", &reason(action, secret), &asker)
}

/// `head` + `step` + `asker` in at most [`PROMPT_MAX`] characters, control
/// characters dropped. The step is cut, never the asker, so the warning
/// always shows whole.
fn compose(head: &str, step: &str, asker: &str) -> String {
    let clean = |t: &str| -> String { t.chars().filter(|ch| !ch.is_control()).collect() };
    let (head, asker) = (clean(head), clean(asker));
    let room = PROMPT_MAX.saturating_sub(head.chars().count() + asker.chars().count());
    format!("{head}{}{asker}", cut(&clean(step), room))
}

/// The step in a refusal ("setting the first vault password needs …").
fn step(action: &str) -> &'static str {
    match action {
        PASSWORD_SET => "setting the first vault password",
        RECOVERY_SETUP => "showing the recovery words before a recovery key is confirmed",
        BACKUP_EXPORT_INITIAL => "a vault backup before a recovery key is confirmed",
        BOX_MOVE_EXPORT => "a box-move export of the vault before a recovery key is confirmed",
        BACKUP_KEY_ADD => "adding a vault backup key before a recovery key is confirmed",
        ISOLATION_LAYOUT => "turning on a root-owned scope for every agent session",
        KERNEL_CHECKS => "turning the kernel checks for agent sessions on or off",
        ADMIN_AGENT => "turning one agent's Admin Agent switch on or off",
        ADMIN_AGENTS => "turning Admin Agents on or off for this server",
        AGENTS_NOPASSWD => "letting agents use sudo without a password",
        _ => "this change with the owner token (making a login an owner or an admin, turning one back on, setting a login's password, setting the person an agent acts for, changing the compliance settings, pairing, keeping or removing a phone, or turning on Remote desktop)",
    }
}

fn command(action: &str) -> &'static str {
    match action {
        PASSWORD_SET => concat!(cli_name!(), " vault confirm-password set"),
        RECOVERY_SETUP => concat!(cli_name!(), " vault recovery show-once (or Settings → Vault → Set up recovery key)"),
        BACKUP_EXPORT_INITIAL => concat!(cli_name!(), " vault backup <folder>"),
        BOX_MOVE_EXPORT => concat!(cli_name!(), " migrate export-secrets"),
        BACKUP_KEY_ADD => concat!(cli_name!(), " vault backup key <age1…>"),
        ISOLATION_LAYOUT => concat!(k2_core::cli_name!(), " agent isolation layout on"),
        KERNEL_CHECKS => concat!(k2_core::cli_name!(), " agent isolation kernel on|off"),
        ADMIN_AGENT => concat!(k2_core::cli_name!(), " admin-agent on|off <workspace>"),
        ADMIN_AGENTS => concat!(k2_core::cli_name!(), " admin-agent beta on|off"),
        AGENTS_NOPASSWD => concat!(k2_core::cli_name!(), " server-login agents-nopasswd on (or Settings → General)"),
        _ => concat!("the ", cli_name!(), " users or ", cli_name!(), " desktop command, the agent principal or compliance settings change (or the ", k2_core::product_name!(), " app's Settings)"),
    }
}

/// No proof came with the step (or one from another check).
pub fn required(action: &str) -> VaultError {
    err(
        CODE,
        403,
        format!(
            "{} needs this computer's own user check first: Touch ID or the Mac's password, Windows Hello, or on a Linux server an owner login's sign-in password. Run {} yourself; it asks for the check. Agents: don't run it; tell your owner.",
            step(action),
            command(action)
        ),
    )
}

/// A token that isn't for this step (another step, folder or key, another
/// caller, used already or expired).
fn again(action: &str) -> VaultError {
    err(
        CODE,
        403,
        format!(
            "{} needs this computer's own user check again: a check works once, within 60 seconds, for this exact step only. Run {} yourself; it asks again. Agents: don't run it; tell your owner.",
            step(action),
            command(action)
        ),
    )
}

/// No check this caller can use exists on this computer.
pub fn unavailable(action: &str) -> VaultError {
    if is_admin_action(action) {
        // 0.47.5: a person reads this (the Kessel sheet, Settings): what is
        // missing and what to do, never a dead end.
        return err(CODE, 409, admin_unavailable_hint());
    }
    err(
        CODE,
        409,
        format!(
            "{} needs this computer's own user check, and none is available to this caller here. The owner does it in person: at the Mac or Windows PC itself, or on a Linux server with an owner login the owner set up. Agents: don't run it, and don't change logins for it; tell your owner.",
            step(action)
        ),
    )
}

/// Why an Admin Agent can't be turned on here, in plain words: no check of
/// this computer's own and no sign-in of the owner's with a password.
pub fn admin_unavailable_hint() -> String {
    "Turning on an Admin Agent needs you to confirm it's you, and this server has no way to yet: no Touch ID or Windows Hello here, and no sign-in of yours with a password. Make your own sign-in (Settings → Admin Access), then turn it on in the agent's Permissions settings. Everything else works without it. Agents: don't run it; tell your owner.".to_string()
}

/// This computer's prompt can't be shown or answered right now (no one at
/// its screen, an SSH-only session).
#[cfg_attr(any(test, not(any(target_os = "macos", windows))), allow(dead_code))]
fn headless(action: &str, why: &str) -> VaultError {
    err(
        CODE,
        409,
        format!(
            "{} needs this computer's own user check, and {why}. Do it at the computer itself, or sign in to {} Connect with an owner login and do it there: that asks for the login's own password. Agents: don't run it; tell your owner.",
            step(action),
            k2_core::brand::PRODUCT_NAME
        ),
    )
}

/// These steps are the owner's: the owner token, or an owner login.
fn owner_human(c: &VaultCaller) -> Result<(), VaultError> {
    if c.is_passport() || !c.actor.is_owner_human() {
        return Err(err("owner_only", 403, "this step is for the server's owner: an owner login, or the owner at this computer. Agents: don't run it; tell your owner."));
    }
    Ok(())
}

/// The checks this caller can use for `action`, here.
pub fn methods(c: &VaultCaller, action: &str) -> Vec<&'static str> {
    if c.is_passport() {
        return vec![];
    }
    match &c.actor {
        // An owner login proves itself with its own password. It changes
        // owner logins as a person already (no owner-token gate there).
        Actor::Login { role: Role::Owner, .. } if action != OWNER_LOGIN => vec![CONNECT_PASSWORD],
        Actor::Owner if c.channel != Channel::Login => match os_method() {
            Some(m) => vec![m],
            // A Linux server with no owner login: a terminal outside K2
            // for its first owner login, and for turning on agent scopes
            // (a tightening; without it such a server could never).
            None if action == OWNER_LOGIN || action == ISOLATION_LAYOUT || action == KERNEL_CHECKS => vec![TERMINAL],
            // 0.47.5: turning a K5 Admin Agent on, on a server whose only
            // sign-in is the owner's own (Admin) account: that account's
            // password (a fresh Linux server, where the first-run form
            // makes an Admin login and links it as the owner).
            None if is_admin_action(action) && !password_logins(action).is_empty() => vec![OWNER_LOGIN_PASSWORD],
            None => vec![],
        },
        _ => vec![],
    }
}

/// The checks the owner token (not a terminal) can use for an
/// [`OWNER_LOGIN`] step here: what a client shows before it asks (`[]`: none,
/// so the step is refused).
#[allow(dead_code)]
pub fn owner_token_methods() -> Vec<&'static str> {
    methods(&VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None }, OWNER_LOGIN)
}

/// [`methods`] for one step (0.46.20): a terminal outside K2 stands in for
/// this computer's check only to make a server's first owner login
/// (`role:<login>` while no owner login exists) or to turn on agent
/// scopes; never for the other owner-login steps (pairing, passwords,
/// admins, Remote desktop, links, Keep, the person an agent acts for, the
/// compliance settings), which a program that leaves K2's process tree
/// could pass.
pub fn methods_for(c: &VaultCaller, action: &str, secret_id: Option<&str>) -> Vec<&'static str> {
    let mut m = methods(c, action);
    if action == OWNER_LOGIN && !secret_id.map(str::trim).is_some_and(|s| s.starts_with("role:")) {
        m.retain(|x| *x != TERMINAL);
    }
    m
}

/// This computer's own check for the owner at it.
fn os_method() -> Option<&'static str> {
    #[cfg(test)]
    {
        fake::get().and_then(|f| f.method)
    }
    #[cfg(not(test))]
    {
        if let Some(f) = fake::from_env() {
            return f.method;
        }
        platform_method(!owner_logins().is_empty())
    }
}

/// Per OS: macOS and Windows have their own prompt; anything else (a Linux
/// server) uses an owner login's password, when there is one.
#[cfg_attr(test, allow(dead_code))]
fn platform_method(has_owner_login: bool) -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some(LOCAL_AUTH)
    } else if cfg!(windows) {
        Some(WINDOWS_HELLO)
    } else if has_owner_login {
        Some(OWNER_LOGIN_PASSWORD)
    } else {
        None
    }
}

/// This server's owner Connect logins that can sign in (not disabled).
pub(crate) fn owner_logins() -> Vec<String> {
    k2_core::connect_users::list_users()
        .unwrap_or_default()
        .into_iter()
        .filter(|u| !u.disabled && u.role == k2_core::connect_users::Role::Owner)
        .map(|u| u.username)
        .collect()
}

/// The logins whose password confirms `action` for the owner token
/// (`owner-login-password`): the owner logins, and for the K5 Admin Agent
/// steps also the owner's own linked accounts ([`owner_accounts`]), owner
/// logins first.
pub(crate) fn password_logins(action: &str) -> Vec<String> {
    let mut out = owner_logins();
    if is_admin_action(action) {
        for u in owner_accounts() {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

/// The owner's own accounts that can sign in: the logins linked as the
/// owner (`ownerAccounts`, set only with the owner token) that are an Owner
/// or Admin login and not turned off, sorted.
pub(crate) fn owner_accounts() -> Vec<String> {
    let Ok(people) = k2_core::notify_prefs::People::load() else {
        return Vec::new();
    };
    let mut out: Vec<String> =
        people.users.iter().filter(|u| !u.disabled && people.is_linked(&u.username)).map(|u| u.username.clone()).collect();
    out.sort();
    out.dedup();
    out
}

/// The daemon's own form of a step's `secretId` (what its token is bound
/// to), checked: the folder, the key, the login. `None` for the steps with
/// no secretId.
pub fn binding(action: &str, secret_id: Option<&str>) -> Result<Option<String>, VaultError> {
    let sid = secret_id.map(str::trim).unwrap_or("");
    let bad = |m: &str| err("bad_secret_id", 400, m.to_string());
    match action {
        PASSWORD_SET | RECOVERY_SETUP => Ok(None),
        BACKUP_EXPORT_INITIAL => match std::fs::canonicalize(sid) {
            Ok(d) if !sid.is_empty() && d.is_dir() => Ok(Some(d.display().to_string())),
            _ => Err(bad("secretId is the backup's folder, and it must exist")),
        },
        BOX_MOVE_EXPORT => match sid.strip_prefix("export:") {
            Some(fp) if !fp.is_empty() && fp.len() <= 96 && fp.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_')) => {
                Ok(Some(format!("export:{fp}")))
            }
            _ => Err(bad("secretId is export:<the new box's move key fingerprint>")),
        },
        BACKUP_KEY_ADD => match sid.strip_prefix("add:") {
            Some(r) => k2_vault::agefmt::Recipient::parse(r.trim()).map(|r| Some(format!("add:{}", r.encode()))).map_err(|_| bad("secretId is add:<age1… recipient>")),
            None => Err(bad("secretId is add:<age1… recipient>")),
        },
        ISOLATION_LAYOUT if sid == ISOLATION_LAYOUT_BINDING => Ok(Some(ISOLATION_LAYOUT_BINDING.to_string())),
        ISOLATION_LAYOUT => Err(bad("secretId is layout:on")),
        KERNEL_CHECKS if sid == KERNEL_CHECKS_BINDING => Ok(Some(KERNEL_CHECKS_BINDING.to_string())),
        KERNEL_CHECKS => Err(bad("secretId is kernel-checks:change")),
        ADMIN_AGENT => {
            admin_gate(action)?;
            crate::admin_agent::check::check_agent_binding(sid).map(Some)
        }
        ADMIN_AGENTS => {
            admin_gate(action)?;
            crate::admin_agent::check::check_beta_binding(sid).map(Some)
        }
        AGENTS_NOPASSWD if sid == AGENTS_NOPASSWD_BINDING => Ok(Some(AGENTS_NOPASSWD_BINDING.to_string())),
        AGENTS_NOPASSWD => Err(bad("secretId is agents-nopasswd:on")),
        _ => {
            const SHAPE: &str = "secretId is role:<username>, admin:<username>, enable:<username>, password:<username>, reset-link:<username>, principal:<workspace id>, compliance-setting:<key=value,...>, pair:<username>, grant:<username>, link:<username>, keep:<phone id>, remove:<phone id> or desktop:console|virtual";
            let (kind, user) = sid.split_once(':').ok_or_else(|| bad(SHAPE))?;
            if kind == COMPLIANCE_SETTING {
                let change = compliance_setting_pairs(user).map_err(bad)?;
                return Ok(Some(format!("{COMPLIANCE_SETTING}:{change}")));
            }
            if !OWNER_LOGIN_KINDS.contains(&kind) {
                return Err(bad(SHAPE));
            }
            if kind == "desktop" {
                let id = user.trim().to_ascii_lowercase();
                return if DESKTOP_SWITCHES.contains(&id.as_str()) { Ok(Some(format!("desktop:{id}"))) } else { Err(bad(SHAPE)) };
            }
            let user = k2_core::connect_users::normalize_username(user).map_err(|e| bad(&e))?;
            Ok(Some(format!("{kind}:{user}")))
        }
    }
}

/// The canonical form of a compliance settings change (what an owner-token
/// change on `/cli/compliance/settings` is bound to): `key=value` pairs
/// joined by `,`, sorted by key, each key once, from
/// [`COMPLIANCE_SETTING_KEYS`]; `enabled` is `true` or `false` and the days
/// are whole numbers (`enabled=false,retentionDays=365`).
pub fn compliance_setting_pairs(raw: &str) -> Result<String, &'static str> {
    const BAD: &str = "a compliance settings change is key=value pairs: enabled=true|false, osPatchDays=<days>, retentionDays=<days>";
    let mut pairs: Vec<(&'static str, String)> = Vec::new();
    for part in raw.split(',') {
        let (k, v) = part.split_once('=').ok_or(BAD)?;
        let key = COMPLIANCE_SETTING_KEYS.iter().copied().find(|c| *c == k.trim()).ok_or(BAD)?;
        if pairs.iter().any(|(seen, _)| *seen == key) {
            return Err(BAD);
        }
        let v = v.trim();
        let value = if key == "enabled" {
            match v {
                "true" | "false" => v.to_string(),
                _ => return Err(BAD),
            }
        } else {
            if v.is_empty() || !v.chars().all(|ch| ch.is_ascii_digit()) {
                return Err(BAD);
            }
            v.parse::<u32>().map_err(|_| BAD)?.to_string()
        };
        pairs.push((key, value));
    }
    pairs.sort_by_key(|(k, _)| *k);
    Ok(pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(","))
}

/// What a token is bound to beyond the step: the caller, and (for the
/// vault's own steps, minted and taken on the same transport) this
/// request's peer.
pub(super) fn bound_stamp(c: &VaultCaller, action: &str) -> String {
    let stamp = c.actor.stamp();
    if action == OWNER_LOGIN || action == ISOLATION_LAYOUT || action == KERNEL_CHECKS || is_admin_action(action) || action == AGENTS_NOPASSWD {
        // Minted on the vault socket or TCP, taken on the users routes,
        // the agent-isolation layout and kernel routes, the admin-agent
        // routes or the agents-nopasswd switch (TCP): the owner only.
        stamp
    } else {
        format!("{stamp}{}", request_peer::bind())
    }
}

/// `/cli/vault/confirm/start` for one of these steps.
pub fn start(c: &VaultCaller, action: &str, secret_id: Option<&str>) -> Result<Value, VaultError> {
    admin_gate(action)?;
    owner_human(c)?;
    let m = methods_for(c, action, secret_id);
    if m.is_empty() {
        return Err(unavailable(action));
    }
    let (server, mut login) = confirm_identity(c);
    let mut owners = None;
    if m.contains(&OWNER_LOGIN_PASSWORD) {
        // The client names the login it asks for; with several, it asks
        // which (`ownerLogins` says how many there are).
        let o = password_logins(action);
        login = (o.len() == 1).then(|| o[0].clone());
        owners = Some(o.len());
    }
    let text = binding(action, secret_id).ok().flatten();
    Ok(json!({
        "methods": m,
        "expiresIn": 60,
        "confirmText": reason(action, text.as_deref().or(secret_id)),
        "server": server,
        "login": login,
        "ownerLogins": owners,
    }))
}

/// `/cli/vault/confirm/finish` for one of these steps: run the check and
/// mint a token bound to (action, the daemon's form of `secret_id`, caller,
/// this request's peer).
#[allow(clippy::too_many_arguments)]
pub fn finish(
    vault: &LocalVault,
    c: &VaultCaller,
    action: &str,
    secret_id: Option<&str>,
    method: &str,
    username: Option<&str>,
    password: Option<&str>,
    ingress: &str,
) -> Result<String, VaultError> {
    admin_gate(action)?;
    owner_human(c)?;
    // 0.47.0: never the vault password, at any step, with
    // the same refusal as every other confirm.
    if method == super::VAULT_PASSWORD_METHOD {
        return Err(super::vault_password_refused());
    }
    let m = methods_for(c, action, secret_id);
    if m.is_empty() {
        return Err(unavailable(action));
    }
    if !m.contains(&method) {
        return Err(err("bad_method", 400, format!("this step takes this computer's own user check: method {}", m.join(" or "))));
    }
    let bound = binding(action, secret_id)?;
    let secret_id = bound.as_deref();
    let stamp = c.actor.stamp();
    // C-9.4: turning an admin agent on takes a throttle slot first, for
    // every method; turning one off never does (C-10.8).
    let admin_off = secret_id.is_some_and(crate::admin_agent::check::is_off);
    let _slot = if is_admin_action(action) && !admin_off { Some(crate::admin_agent::check::on_slot()?) } else { None };
    let res = match method {
        LOCAL_AUTH | WINDOWS_HELLO if is_admin_action(action) => os_check_as(action, method, &prompt(action, secret_id), !admin_off),
        LOCAL_AUTH | WINDOWS_HELLO => os_check(action, method, &prompt(action, secret_id)),
        CONNECT_PASSWORD => match &c.actor {
            Actor::Login { username, .. } => super::check_connect_password(vault, username, password.unwrap_or("")),
            _ => Err(err("bad_method", 400, "connect-password is for a Connect login")),
        },
        OWNER_LOGIN_PASSWORD => owner_login_check(vault, action, username, password.unwrap_or("")),
        _ => {
            // TERMINAL: the first owner login of a server with no other
            // check, from a terminal outside K2. What it is (Steward,
            // 0.46.20): it refuses a background program (an agent's
            // non-interactive run has no TTY); it is not a barrier against
            // anyone with root on the server, who can open an interactive
            // SSH TTY and pass it.
            if c.channel == Channel::Tty {
                Ok(())
            } else {
                Err(err(
                    CODE,
                    403,
                    format!(
                        "this check is a terminal outside {}: run the {} users command yourself, from your own SSH login or terminal. Agents: don't run it; tell your owner.",
                        k2_core::brand::PRODUCT_NAME,
                        k2_core::brand::CLI_NAME
                    ),
                ))
            }
        }
    };
    match res {
        Ok(()) => {
            let t = vault.confirm.mint(action, secret_id, &bound_stamp(c, action), method);
            crate::vault::auth_audit("vault-confirm", &stamp, &format!("ok {action} via {method}"), ingress);
            Ok(t)
        }
        Err(e) => {
            crate::vault::auth_audit("vault-confirm", &stamp, &format!("deny {action} via {method}: {}", e.code), ingress);
            Err(e)
        }
    }
}

/// The step itself: take its token, which one of this caller's checks
/// must have minted for this exact step.
pub fn take(vault: &LocalVault, c: &VaultCaller, action: &str, secret: Option<&str>, token: Option<&str>) -> Result<HumanProof, VaultError> {
    admin_gate(action)?;
    owner_human(c)?;
    let m = methods(c, action);
    if m.is_empty() {
        return Err(unavailable(action));
    }
    let t = token.map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| required(action))?;
    let proof = vault.confirm.take(t, action, secret, &bound_stamp(c, action)).map_err(|_| again(action))?;
    match &proof {
        HumanProof::Confirmed { method } if m.contains(&method.as_str()) => Ok(proof),
        // 0.46.17: the owner's phone answered this step's card with an owner
        // login's own password (`phone`): never minted for an owner-login
        // change, nor from the vault password.
        HumanProof::Confirmed { method } if method == super::phone::METHOD && super::phone::eligible(action) => Ok(proof),
        _ => Err(again(action)),
    }
}

/// With the owner token: making a login an owner, setting a login's
/// password, pairing a phone for the owner's own login, or turning remote
/// desktop on (`binding` = `role:<user>` / `password:<user>` /
/// `pair:<user>` / `desktop:<switch>`). A
/// token from `/cli/vault/confirm/finish` (the CLI, any Linux server), or,
/// with none, this computer's own prompt right now (a Mac or a Windows PC:
/// the K2 app needs nothing more).
pub fn owner_login_change(binding: &str, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    owner_login_change_on(None, binding, token, ingress)
}

/// [`owner_login_change`] on a given vault (tests); `None`: the daemon's.
pub(crate) fn owner_login_change_on(_vault: Option<&LocalVault>, binding: &str, _token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    // 0.47.0: no confirm for these steps (making an Owner or
    // Admin, a login's password or reset link, turning a login back on,
    // pairing or keeping or removing a phone, remote desktop and its
    // grants, the person an agent acts for, the compliance settings,
    // linking a login to the owner). The role decides: each route checks
    // who may make the change before it gets here. A confirm token from an
    // older client is ignored. The step is still audited.
    crate::vault::auth_audit("owner-login-check", "owner", &format!("ok {binding} by role"), ingress);
    Ok(())
}

/// Agent Isolation M2 B4: turning on a root-owned scope for every agent
/// session (`k2 agent isolation layout on`), by the owner token or an owner
/// login (`c`). The same checks as [`owner_login_change`]: a token from
/// `/cli/vault/confirm/finish` for [`ISOLATION_LAYOUT`] /
/// [`ISOLATION_LAYOUT_BINDING`], minted for this caller (an owner login with
/// its own password; the owner token with this computer's check, an owner
/// login's password on a Linux server, or a terminal outside K2 on a server
/// with no owner login), or, with none, this computer's own prompt right
/// now where it has one. An admin login and a passport are refused.
pub fn isolation_layout_change(c: &VaultCaller, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    isolation_layout_change_on(None, c, token, ingress)
}

/// [`isolation_layout_change`] on a given vault (tests); `None`: the daemon's.
pub(crate) fn isolation_layout_change_on(_vault: Option<&LocalVault>, c: &VaultCaller, _token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    // 0.47.0: the owner's role decides (the owner token or an owner login,
    // never an admin or a passport); no confirm.
    let res = owner_human(c);
    let outcome = match &res {
        Ok(()) => format!("ok {ISOLATION_LAYOUT_BINDING}"),
        Err(e) => format!("deny {ISOLATION_LAYOUT_BINDING}: {}", e.code),
    };
    crate::vault::auth_audit("isolation-layout-check", &c.actor.stamp(), &outcome, ingress);
    res
}

/// K5 Admin Agent (prd-k5-admin-agent-v3 C-9, C-10.7): one agent's switch
/// (`ADMIN_AGENT`) or the server's (`ADMIN_AGENTS`), by the owner token or
/// an Owner login (`c`), bound to `binding` (the direction and target). A
/// token from `/cli/vault/confirm/finish` minted for this caller, or, with
/// none, this computer's own prompt right now where it has one. Never the
/// `terminal` method. Turning on takes a throttle slot; turning off never
/// does. An Admin login and a passport are refused (`owner_only`).
pub fn admin_agent_change(c: &VaultCaller, action: &str, binding: &str, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    admin_agent_change_on(None, c, action, binding, token, ingress)
}

/// [`admin_agent_change`] on a given vault (tests); `None`: the daemon's.
pub(crate) fn admin_agent_change_on(vault: Option<&LocalVault>, c: &VaultCaller, action: &str, binding: &str, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    // Off in this build: refused before anything, with no audit line (L-3).
    admin_gate(action)?;
    let off = crate::admin_agent::check::is_off(binding);
    let res = owner_human(c).and_then(|()| match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => match vault {
            Some(v) => take(v, c, action, Some(binding), Some(t)).map(|_| ()),
            None => crate::vault::get().and_then(|v| take(&v, c, action, Some(binding), Some(t)).map(|_| ())),
        },
        None => match methods(c, action).into_iter().find(|m| matches!(*m, LOCAL_AUTH | WINDOWS_HELLO)) {
            Some(method) => {
                let _slot = if off { None } else { Some(crate::admin_agent::check::on_slot()?) };
                os_check_as(action, method, &prompt(action, Some(binding)), !off)
            }
            None if methods(c, action).is_empty() => Err(unavailable(action)),
            None => Err(required(action)),
        },
    });
    let outcome = match &res {
        Ok(()) => format!("ok {action} {binding}"),
        Err(e) => format!("deny {action} {binding}: {}", e.code),
    };
    crate::vault::auth_audit("admin-agent-check", &c.actor.stamp(), &outcome, ingress);
    res
}

/// How many of this computer's own prompts may show in
/// [`PROMPT_WINDOW_SECS`] (0.46.20): past it, a step is refused before any
/// prompt shows, so nothing can flood the owner with prompts.
pub const PROMPT_LIMIT: usize = 3;

/// The prompt's asker when nothing names one (the owner key over TCP).
pub const ASKED_BY_OWNER_KEY: &str = " (asked by a program using the owner key; decline if you didn't just ask)";
pub const PROMPT_WINDOW_SECS: u64 = 60;

/// Which prompt bucket this request's asker counts against: one per caller
/// kind, so a program holding the owner key can't use up the prompts of a
/// person's own sign-in or of a terminal on this computer. The owner key
/// over TCP says nothing about which program presents it, so every such
/// caller (the desktop app included) shares `owner-key`.
pub fn prompt_bucket() -> &'static str {
    let b = request_peer::bind();
    if b.starts_with("@login:") {
        "login"
    } else if b.starts_with("@sid:") {
        "terminal"
    } else {
        "owner-key"
    }
}

/// Take one prompt slot in this asker's bucket, or refuse (429
/// `rate_limited`). Called right before this computer's real prompt shows
/// (never for a test's fake check).
#[cfg_attr(test, allow(dead_code))]
fn prompt_slot() -> Result<(), VaultError> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static SLOTS: OnceLock<Mutex<HashMap<&'static str, Vec<std::time::Instant>>>> = OnceLock::new();
    let mut g = SLOTS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|p| p.into_inner());
    take_slot(g.entry(prompt_bucket()).or_default(), std::time::Instant::now())
}

/// [`prompt_slot`] on a given list of recent prompts.
fn take_slot(g: &mut Vec<std::time::Instant>, now: std::time::Instant) -> Result<(), VaultError> {
    g.retain(|t| now.duration_since(*t) < std::time::Duration::from_secs(PROMPT_WINDOW_SECS));
    if g.len() >= PROMPT_LIMIT {
        return Err(err(
            "rate_limited",
            429,
            "this computer was asked for its own check several times in the last minute: wait a minute and try again. Agents: don't retry; tell your owner.",
        ));
    }
    g.push(now);
    Ok(())
}

/// This computer's owner check for turning the kernel checks on or off:
/// a token from `/cli/vault/confirm/finish` for [`KERNEL_CHECKS`] /
/// [`KERNEL_CHECKS_BINDING`] minted for this caller, or this computer's own
/// prompt where it has one. A token for any other action is refused.
pub fn kernel_checks_change(c: &VaultCaller, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    kernel_checks_change_on(None, c, token, ingress)
}

/// [`kernel_checks_change`] on a given vault (tests); `None`: the daemon's.
pub(crate) fn kernel_checks_change_on(_vault: Option<&LocalVault>, c: &VaultCaller, _token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    // 0.47.0: the owner's role decides; no confirm.
    let res = owner_human(c);
    let outcome = match &res {
        Ok(()) => format!("ok {KERNEL_CHECKS_BINDING}"),
        Err(e) => format!("deny {KERNEL_CHECKS_BINDING}: {}", e.code),
    };
    crate::vault::auth_audit("kernel-checks-check", &c.actor.stamp(), &outcome, ingress);
    res
}

/// This computer's owner check for turning "Agents can use sudo without a
/// password" on: a token from `/cli/vault/confirm/finish` for
/// [`AGENTS_NOPASSWD`] / [`AGENTS_NOPASSWD_BINDING`] minted for this caller,
/// or this computer's own prompt where it has one. A loosening: a Linux
/// server with no owner login and no prompt has no way (never a terminal
/// fallback).
pub fn agents_nopasswd_on(c: &VaultCaller, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    agents_nopasswd_on_with(None, c, token, ingress)
}

/// [`agents_nopasswd_on`] on a given vault (tests); `None`: the daemon's.
pub(crate) fn agents_nopasswd_on_with(vault: Option<&LocalVault>, c: &VaultCaller, token: Option<&str>, ingress: &str) -> Result<(), VaultError> {
    let res = owner_human(c).and_then(|()| match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => match vault {
            Some(v) => take(v, c, AGENTS_NOPASSWD, Some(AGENTS_NOPASSWD_BINDING), Some(t)).map(|_| ()),
            None => crate::vault::get().and_then(|v| take(&v, c, AGENTS_NOPASSWD, Some(AGENTS_NOPASSWD_BINDING), Some(t)).map(|_| ())),
        },
        None => match methods(c, AGENTS_NOPASSWD).into_iter().find(|m| matches!(*m, LOCAL_AUTH | WINDOWS_HELLO)) {
            Some(method) => os_check(AGENTS_NOPASSWD, method, &prompt(AGENTS_NOPASSWD, Some(AGENTS_NOPASSWD_BINDING))),
            None if methods(c, AGENTS_NOPASSWD).is_empty() => Err(unavailable(AGENTS_NOPASSWD)),
            None => Err(required(AGENTS_NOPASSWD)),
        },
    });
    let outcome = match &res {
        Ok(()) => format!("ok {AGENTS_NOPASSWD_BINDING}"),
        Err(e) => format!("deny {AGENTS_NOPASSWD_BINDING}: {}", e.code),
    };
    crate::vault::auth_audit("agents-nopasswd-check", &c.actor.stamp(), &outcome, ingress);
    res
}

/// An owner login's sign-in password. `username` names the login; with
/// none given, the server's only owner login.
pub(super) fn owner_login_check(vault: &LocalVault, action: &str, username: Option<&str>, password: &str) -> Result<(), VaultError> {
    // The K5 Admin Agent steps also take the owner's own linked account.
    let owners = password_logins(action);
    let user = match username.map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) => {
            let u = k2_core::connect_users::normalize_username(u).unwrap_or_else(|_| u.to_lowercase());
            if !owners.contains(&u) {
                let what = if is_admin_action(action) { "an owner login or the owner's own account" } else { "an owner login" };
                return Err(err("confirm_failed", 403, format!("{u} isn't {what} on this server ({CLI_NAME} users list)")));
            }
            u
        }
        None if owners.len() == 1 => owners[0].clone(),
        None if owners.is_empty() => return Err(unavailable(action)),
        None => return Err(err("username_required", 400, "this server has more than one owner login: say which (username)")),
    };
    super::check_connect_password(vault, &user, password)
}

/// Run this computer's own prompt for `action`.
pub(super) fn os_check(action: &str, method: &str, shown: &str) -> Result<(), VaultError> {
    os_check_as(action, method, shown, true)
}

/// [`os_check`], taking a slot of the prompt limit only when `throttled`
/// (turning an admin agent off never does, C-10.8).
fn os_check_as(action: &str, method: &str, shown: &str, throttled: bool) -> Result<(), VaultError> {
    #[cfg(test)]
    {
        let _ = (action, method, throttled);
        fake::note_prompt(shown);
        match fake::get() {
            Some(f) if f.approve => Ok(()),
            _ => Err(err("confirm_failed", 403, "not approved")),
        }
    }
    #[cfg(not(test))]
    {
        if let Some(f) = fake::from_env() {
            return if f.approve { Ok(()) } else { Err(err("confirm_failed", 403, "not approved")) };
        }
        // 0.46.20: never more than a few real prompts a minute (turning an
        // admin-agent switch off is never throttled, C-10.8).
        if throttled {
            prompt_slot()?;
        }
        match method {
            LOCAL_AUTH => mac_check(action, shown),
            _ => windows_hello(action, shown),
        }
    }
}

#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
fn mac_check(action: &str, shown: &str) -> Result<(), VaultError> {
    use crate::vault::local_auth::{ask, Answer};
    match ask(shown) {
        Answer::Approved => Ok(()),
        Answer::Declined(h) => Err(err("confirm_failed", 403, h)),
        Answer::Unavailable(h) => Err(headless(action, &h)),
    }
}

#[cfg(not(target_os = "macos"))]
#[cfg_attr(test, allow(dead_code))]
fn mac_check(_action: &str, _shown: &str) -> Result<(), VaultError> {
    Err(err("bad_method", 400, "local-auth is only on a Mac"))
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn windows_hello(action: &str, shown: &str) -> Result<(), VaultError> {
    use crate::vault::windows_presence::{confirm, Answer};
    match confirm(shown) {
        Answer::Approved => Ok(()),
        Answer::Declined(h) => Err(err("confirm_failed", 403, h)),
        Answer::Unavailable(h) => Err(headless(action, &h)),
    }
}

#[cfg(not(windows))]
#[cfg_attr(test, allow(dead_code))]
fn windows_hello(_action: &str, _shown: &str) -> Result<(), VaultError> {
    Err(err("bad_method", 400, "windows-hello is only on Windows"))
}

/// Test seams: this computer's check, never a real prompt.
///
/// - Unit tests: per test thread (tests running side by side don't see
///   each other's).
/// - A test-build daemon (the integration tests' daemons,
///   `k2_core::TEST_BUILD`): `K2_TEST_PRESENCE` = `approve` (unset: the
///   person at the computer approves), `decline`, or `none` (no check of
///   its own, like a Linux server). A release build never reads it.
pub mod fake {
    #[derive(Debug, Clone, Copy)]
    pub struct Fake {
        /// The check this computer offers the owner (`None`: none).
        pub method: Option<&'static str>,
        /// The person's answer to a `local-auth` / `windows-hello` prompt.
        pub approve: bool,
    }

    pub const ENV: &str = "K2_TEST_PRESENCE";

    #[cfg(test)]
    thread_local! {
        static FAKE: std::cell::Cell<Option<Fake>> = const { std::cell::Cell::new(None) };
    }

    #[cfg(test)]
    pub fn set(f: Option<Fake>) {
        FAKE.with(|c| c.set(f));
    }

    #[cfg(test)]
    pub fn get() -> Option<Fake> {
        FAKE.with(std::cell::Cell::get)
    }

    #[cfg(test)]
    thread_local! {
        static PROMPT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }

    /// Unit tests: the person at this computer approves every check on this
    /// test thread until the guard drops.
    #[cfg(test)]
    #[must_use]
    pub fn approving() -> Approving {
        set(Some(Fake { method: Some(super::LOCAL_AUTH), approve: true }));
        Approving
    }

    #[cfg(test)]
    pub struct Approving;

    #[cfg(test)]
    impl Drop for Approving {
        fn drop(&mut self) {
            set(None);
        }
    }

    /// The text the last prompt on this test thread showed.
    #[cfg(test)]
    pub fn last_prompt() -> Option<String> {
        PROMPT.with(|p| p.borrow().clone())
    }

    #[cfg(test)]
    pub(super) fn note_prompt(t: &str) {
        PROMPT.with(|p| *p.borrow_mut() = Some(t.to_string()));
    }

    /// A test-build daemon's check (see the module doc); `None` in a
    /// release build.
    #[cfg_attr(test, allow(dead_code))]
    pub fn from_env() -> Option<Fake> {
        if !k2_core::TEST_BUILD {
            return None;
        }
        Some(parse(std::env::var(ENV).ok().as_deref()))
    }

    pub fn parse(v: Option<&str>) -> Fake {
        match v {
            None | Some("approve") => Fake { method: Some(super::LOCAL_AUTH), approve: true },
            Some("decline") => Fake { method: Some(super::LOCAL_AUTH), approve: false },
            Some("none") => Fake { method: None, approve: false },
            Some(other) => panic!("{ENV}={other:?}: use approve, decline or none"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_os_offers_its_own_check_and_linux_needs_an_owner_login() {
        if cfg!(target_os = "macos") {
            assert_eq!(platform_method(false), Some(LOCAL_AUTH));
        } else if cfg!(windows) {
            assert_eq!(platform_method(false), Some(WINDOWS_HELLO));
        } else {
            assert_eq!(platform_method(true), Some(OWNER_LOGIN_PASSWORD));
            assert_eq!(platform_method(false), None, "no owner login: no check, so the steps are refused");
        }
    }

    #[test]
    fn owner_logins_are_the_enabled_owner_role_logins() {
        use k2_core::connect_users::{add_user, set_disabled, set_role, Role};
        let _home = crate::test_support::TempHome::new();
        assert!(owner_logins().is_empty());
        add_user("rosa", "password123").expect("rosa");
        set_role("rosa", Role::Owner).expect("owner");
        add_user("maxi", "password123").expect("maxi");
        set_role("maxi", Role::Admin).expect("admin");
        add_user("oldo", "password123").expect("oldo");
        set_role("oldo", Role::Owner).expect("owner 2");
        set_disabled("oldo", true).expect("disable");
        assert_eq!(owner_logins(), vec!["rosa".to_string()]);
    }

    #[test]
    fn the_prompt_names_the_step_and_the_asker() {
        let pn = k2_core::brand::PRODUCT_NAME;
        let r = k2_vault::agefmt::Identity::generate().recipient();
        let cases = [
            (PASSWORD_SET, None, format!("set your first {pn} vault password")),
            (RECOVERY_SETUP, None, format!("show your {pn} vault recovery words")),
            (BACKUP_EXPORT_INITIAL, Some("/tmp/bk".to_string()), format!("make a {pn} vault backup in /tmp/bk")),
            (BOX_MOVE_EXPORT, Some("export:ab12cd".to_string()), format!("export your {pn} vault to another server (move key ab12cd)")),
            (BACKUP_KEY_ADD, Some(format!("add:{}", r.encode())), format!("add a {pn} vault backup key ({})", r.fingerprint())),
            (OWNER_LOGIN, Some("role:eve".to_string()), "make login eve an owner of this server".to_string()),
            (OWNER_LOGIN, Some("password:eve".to_string()), "set a new password for login eve".to_string()),
            (OWNER_LOGIN, Some("reset-link:mia".to_string()), "make a password reset link for login mia".to_string()),
            (OWNER_LOGIN, Some("principal:5e2c9a10-0000-4000-8000-00000000b007".to_string()), "set the person agent 5e2c9a10-0000-4000-8000-00000000b007 acts for".to_string()),
            (OWNER_LOGIN, Some("compliance-setting:enabled=false,retentionDays=365".to_string()), "change the compliance settings: enabled=false,retentionDays=365".to_string()),
            (OWNER_LOGIN, Some("admin:eve".to_string()), "make login eve an admin of this server".to_string()),
            (OWNER_LOGIN, Some("enable:eve".to_string()), "turn the admin login eve back on".to_string()),
            (OWNER_LOGIN, Some("pair:eve".to_string()), "pair a phone that signs in as your login eve".to_string()),
            (OWNER_LOGIN, Some("desktop:console".to_string()), "turn on Remote desktop: people you allow can watch and control this computer's screen".to_string()),
        ];
        for (a, s, want) in cases {
            assert_eq!(reason(a, s.as_deref()), want, "{a}");
        }
        let p = request_peer::scoped(request_peer::Peer { bind: "@sid:9".into(), asker: Some("agent scout in a K2 terminal".into()) }, || prompt(RECOVERY_SETUP, None));
        assert_eq!(p, format!("show your {pn} vault recovery words (asked from agent scout in a K2 terminal)"));
        // The owner-key warning stays whole after K2 Design's words.
        assert_eq!(prompt(OWNER_LOGIN, Some("role:eve")), format!("make login eve an owner of this server{ASKED_BY_OWNER_KEY}"));
        // No control characters reach the prompt.
        assert!(!reason(BACKUP_EXPORT_INITIAL, Some("/tmp/a\nb\u{1b}[2J")).chars().any(char::is_control));
    }

    #[test]
    fn bindings_are_the_daemons_own_form() {
        let r = k2_vault::agefmt::Identity::generate().recipient().encode();
        assert_eq!(binding(PASSWORD_SET, Some("ignored")).expect("none"), None);
        assert_eq!(binding(BACKUP_KEY_ADD, Some(&format!("add: {r} "))).expect("key"), Some(format!("add:{r}")));
        assert_eq!(binding(BACKUP_KEY_ADD, Some("remove:x")).expect_err("not an add").code, "bad_secret_id");
        assert_eq!(binding(BOX_MOVE_EXPORT, Some("export:ab12")).expect("fp"), Some("export:ab12".into()));
        assert_eq!(binding(BOX_MOVE_EXPORT, Some("export:a b")).expect_err("bad fp").code, "bad_secret_id");
        assert_eq!(binding(OWNER_LOGIN, Some("role:Eve")).expect("login"), Some("role:eve".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("superuser:eve")).expect_err("kind").code, "bad_secret_id");
        assert_eq!(binding(OWNER_LOGIN, Some("reset-link:Mia")).expect("reset link"), Some("reset-link:mia".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("admin:Eve")).expect("admin"), Some("admin:eve".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("enable:Eve")).expect("enable"), Some("enable:eve".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("principal:5E2C9A10-0000-4000-8000-00000000B007")).expect("workspace"), Some("principal:5e2c9a10-0000-4000-8000-00000000b007".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("pair:Eve")).expect("pair"), Some("pair:eve".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("desktop:Console")).expect("desktop"), Some("desktop:console".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("desktop:virtual")).expect("virtual"), Some("desktop:virtual".into()));
        assert_eq!(binding(OWNER_LOGIN, Some("desktop:other")).expect_err("no such desktop").code, "bad_secret_id");
        assert_eq!(binding(BACKUP_EXPORT_INITIAL, Some("/no/such/folder/k2")).expect_err("folder").code, "bad_secret_id");
        // A compliance settings change: sorted by key, numbers re-read, case
        // kept; anything else is refused.
        assert_eq!(
            binding(OWNER_LOGIN, Some("compliance-setting:retentionDays=0365, enabled=false")).expect("change"),
            Some("compliance-setting:enabled=false,retentionDays=365".into())
        );
        assert_eq!(
            binding(OWNER_LOGIN, Some("compliance-setting:osPatchDays=7,retentionDays=400,enabled=true")).expect("change"),
            Some("compliance-setting:enabled=true,osPatchDays=7,retentionDays=400".into())
        );
        for bad in ["", "enabled", "enabled=yes", "Enabled=true", "retentionDays=-1", "retentionDays=", "enabled=true,enabled=false", "other=1", "retentionDays=99999999999"] {
            assert_eq!(binding(OWNER_LOGIN, Some(&format!("compliance-setting:{bad}"))).expect_err(bad).code, "bad_secret_id", "{bad}");
        }
    }

    /// A Mac with no one at its screen (an SSH-only session): 409 with the
    /// Connect-login way, not a declined check.
    #[test]
    fn a_prompt_nobody_can_answer_is_a_409_with_the_connect_login_way() {
        let e = headless(RECOVERY_SETUP, "this Mac couldn't show its Touch ID or password prompt (no one at its screen?)");
        assert_eq!((e.code, e.status), (CODE, 409));
        assert!(e.hint.contains("Connect with an owner login") && e.hint.contains("no one at its screen"), "{}", e.hint);
        assert!(e.hint.contains("tell your owner"), "{}", e.hint);
    }

    /// 0.46.20 (S3): this computer's prompt shows at most PROMPT_LIMIT times
    /// a minute; the next step is refused before any prompt, and a slot
    /// frees once the minute has passed.
    #[test]
    fn real_prompts_are_capped_per_minute() {
        let start = std::time::Instant::now();
        let mut g = Vec::new();
        for i in 0..PROMPT_LIMIT {
            take_slot(&mut g, start + std::time::Duration::from_secs(i as u64)).expect("a prompt slot");
        }
        let e = take_slot(&mut g, start + std::time::Duration::from_secs(10)).expect_err("past the cap");
        assert_eq!((e.code, e.status), ("rate_limited", 429));
        assert!(e.hint.contains("Agents: don't retry"), "{}", e.hint);
        take_slot(&mut g, start + std::time::Duration::from_secs(PROMPT_WINDOW_SECS + 1)).expect("a minute later");
    }

    /// 0.46.20 (R4): each caller kind has its own prompt bucket: a full
    /// owner-key bucket leaves a person's sign-in and a terminal theirs.
    #[test]
    fn each_caller_kind_has_its_own_prompt_bucket() {
        use request_peer::{scoped, Peer};
        let kind = |bind: &str| scoped(Peer { bind: bind.into(), asker: None }, prompt_bucket);
        assert_eq!(prompt_bucket(), "owner-key", "the owner key over TCP: nothing more known");
        assert_eq!(kind(""), "owner-key");
        assert_eq!(kind("@login:0123456789abcdef"), "login");
        assert_eq!(kind("@sid:42"), "terminal");
        let start = std::time::Instant::now();
        let mut buckets: std::collections::HashMap<&str, Vec<std::time::Instant>> = std::collections::HashMap::new();
        for i in 0..PROMPT_LIMIT {
            take_slot(buckets.entry(kind("")).or_default(), start + std::time::Duration::from_secs(i as u64)).expect("owner-key slot");
        }
        assert!(take_slot(buckets.entry(kind("")).or_default(), start).is_err(), "the owner-key bucket is full");
        take_slot(buckets.entry(kind("@login:aa")).or_default(), start).expect("a person's own sign-in still gets its prompt");
        take_slot(buckets.entry(kind("@sid:7")).or_default(), start).expect("a terminal still gets its prompt");
    }

    /// 0.46.20 (R4): a long phone name (or id) is cut, never the warning:
    /// the whole prompt fits this computer's limit and ends with it.
    #[test]
    fn a_long_phone_name_never_cuts_the_owner_key_warning() {
        let _home = k2_core::test_env::TempHome::new();
        let long = "p".repeat(300);
        for secret in [format!("keep:{long}"), format!("remove:{long}"), format!("role:{long}")] {
            let p = prompt(OWNER_LOGIN, Some(&secret));
            assert!(p.ends_with(ASKED_BY_OWNER_KEY), "{p}");
            assert!(p.chars().count() <= PROMPT_MAX, "{} chars: {p}", p.chars().count());
        }
        let p = prompt(OWNER_LOGIN, Some(&format!("keep:{long}")));
        assert!(p.contains(&format!("{}…", "p".repeat(PHONE_NAME_MAX - 1))), "the phone is cut to its limit: {p}");
        // Whatever the step's length, the step is cut and the asker kept.
        let step = format!("make login {} an owner of this server", "q".repeat(400));
        let p = compose("K2: ", &step, ASKED_BY_OWNER_KEY);
        assert!(p.starts_with("K2: make login q") && p.ends_with(&format!("q…{ASKED_BY_OWNER_KEY}")), "{p}");
        assert_eq!(p.chars().count(), PROMPT_MAX, "{p}");
    }

    /// 0.46.20 (S3): over TCP with the owner key the prompt says a program
    /// asked, not a person in the app.
    #[test]
    fn an_owner_key_prompt_says_a_program_asked() {
        let p = prompt(OWNER_LOGIN, Some("pair:eve"));
        assert!(p.contains("pair a phone that signs in as your login eve") && p.contains("asked by a program using the owner key"), "{p}");
    }

    /// 0.46.20 (S2): a terminal outside K2 stands in only for a server's
    /// first owner login, never for the other owner-key steps.
    #[test]
    fn the_terminal_check_is_only_for_the_first_owner_login() {
        fake::set(Some(fake::Fake { method: None, approve: false }));
        let c = VaultCaller { actor: Actor::Owner, channel: Channel::Tty, session_id: None };
        assert_eq!(methods_for(&c, OWNER_LOGIN, Some("role:rosa")), vec![TERMINAL]);
        for sid in ["pair:rosa", "password:rosa", "admin:rosa", "enable:rosa", "grant:rosa", "link:rosa", "keep:x", "remove:x", "desktop:console", "principal:5e2c9a10-0000-4000-8000-00000000b007", "compliance-setting:enabled=false"] {
            assert!(methods_for(&c, OWNER_LOGIN, Some(sid)).is_empty(), "{sid}");
        }
        fake::set(None);
    }

    #[test]
    fn a_test_build_daemon_reads_its_check_from_the_env() {
        assert!(matches!(fake::parse(None), fake::Fake { method: Some(LOCAL_AUTH), approve: true }));
        assert!(matches!(fake::parse(Some("decline")), fake::Fake { method: Some(LOCAL_AUTH), approve: false }));
        assert!(matches!(fake::parse(Some("none")), fake::Fake { method: None, .. }));
        assert!(std::panic::catch_unwind(|| fake::parse(Some("maybe"))).is_err(), "a typo fails loudly");
    }
}

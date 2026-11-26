//! Who a Thread post or a Chatter line is from, as people see it.
//!
//! The owner's default sender is empty, `owner` or the reserved value the
//! CLI sends when it runs outside any session. A Thread post from it is the
//! room's (`unbound_overlay_from`). A Chatter line shows the owner's display
//! name for it only when the owner sent it (the owner token or an Owner
//! login); anyone else who sends it, or the owner's own name, is shown as
//! who they are. A note the daemon writes itself shows the product's name.
//! None of them shows the reserved value to a person.

use std::collections::HashMap;

use k2_core::brand::PRODUCT_NAME;
use k2_core::overlay::doc::{AUTHOR_SYSTEM, AUTHOR_UNKNOWN};

/// The reserved default sender: what the CLI sends when it runs outside
/// any session and names no sender. A wire value, the same in every
/// brand; Thread and Chatter never show it to a person.
pub(super) const RESERVED_SENDER: &str = "k2";

/// The stamp on a note the daemon writes itself (`[from k2] ...` in the
/// agent's terminal). Chatter shows the product's name for it.
pub(crate) const SERVER_SENDER: &str = RESERVED_SENDER;

/// `from` (trimmed) names no one but the owner's default: empty, the
/// reserved [`RESERVED_SENDER`] or `owner`, ASCII case-insensitive.
pub(super) fn is_owner_default_sender(trimmed: &str) -> bool {
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case(RESERVED_SENDER) || trimmed.eq_ignore_ascii_case("owner")
}

/// Who a Chatter line is from, as the code that records it vouches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatterFrom<'a> {
    /// The owner token or an Owner login, with `from` as sent: the owner's
    /// default sender is the owner's display name.
    Owner(&'a str),
    /// A note the daemon writes itself: the product's name, marked system.
    Server,
    /// Anyone else. `from` is what the line was sent as (a stamped address,
    /// a login, a Postal address, a daemon stamp); `identity` is who the
    /// credential says it is, shown when `from` would read as the owner.
    Caller { from: &'a str, identity: &'a str },
    /// An API key (`/v1`), with `from` as its request said: shown as
    /// [`api_key_label`], the key's id kept in `apiKeyId`.
    ApiKey { from: &'a str, id: &'a str },
}

impl<'a> ChatterFrom<'a> {
    /// A sender with no credential to fall back on (a daemon stamp, a
    /// Postal address, a paired server's agent).
    pub(crate) fn as_sent(from: &'a str) -> Self {
        ChatterFrom::Caller { from, identity: "" }
    }

    /// A person by its key (`owner`, or a Connect login's username): the
    /// owner token or an Owner login is the owner; anyone else is its key.
    pub(crate) fn person(key: &'a str, from: &'a str) -> Self {
        let owner = key == "owner"
            || matches!(k2_core::connect_users::role_for_user(key), Some(k2_core::connect_users::Role::Owner));
        if owner {
            ChatterFrom::Owner(from)
        } else {
            ChatterFrom::Caller { from, identity: key }
        }
    }

    /// What the line was sent as, for finding the sender's own mailbox. An
    /// API key has none: its `from` is a label, never a workspace.
    pub(super) fn sent(self) -> Option<&'a str> {
        match self {
            ChatterFrom::Owner(from) | ChatterFrom::Caller { from, .. } => Some(from),
            ChatterFrom::Server | ChatterFrom::ApiKey { .. } => None,
        }
    }
}

/// What people see for a line an API key sent as `from`:
/// `<from> (via API key <key name>)`, the key's name being its label, else
/// its id. A `from` that reads as the owner (empty, the reserved default,
/// `owner` or the owner's own name; `/v1` fills an empty one with the
/// owner's name) is left out: `API key <key name>`. Never the bare `from`,
/// so a key can label its lines but never pass as an agent or a person.
/// The suffix is the daemon's alone: [`api_key_from_part`] takes any
/// `(via API key ...)` and every control character out of `from` first.
pub(crate) fn api_key_label(from: &str, id: &str, owner_name: &str) -> String {
    let name = k2_core::api_keys::key_label(id).map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
    let name = name.as_deref().unwrap_or(id);
    let part = api_key_from_part(from);
    let t = part.as_str();
    if is_owner_default_sender(t) || t.eq_ignore_ascii_case(owner_name.trim()) {
        format!("API key {name}")
    } else {
        format!("{t} (via API key {name})")
    }
}

/// An API key's `from` with the daemon's own marks taken out: control
/// characters (newlines too) become spaces, every `(via API key ...)`
/// (any case, through its closing parenthesis or the end) goes, and runs
/// of spaces become one.
pub(crate) fn api_key_from_part(from: &str) -> String {
    const MARK: &str = "(via api key";
    let mut s: String = from.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    while let Some(at) = s.to_ascii_lowercase().find(MARK) {
        let end = s[at..].find(')').map_or(s.len(), |i| at + i + 1);
        s.replace_range(at..end, " ");
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A Chatter line's sender as stored: `from` for people, the value as
/// sent when that differs (`fromRaw`), `senderKind`, and `apiKeyId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShownSender {
    pub from: String,
    pub raw: Option<String>,
    pub kind: Option<&'static str>,
    pub api_key_id: Option<String>,
}

/// [`ChatterFrom`] as stored. Only [`ChatterFrom::Owner`] is ever shown
/// as the owner: any other sender whose `from` is the owner's default or
/// the owner's own name is shown as its credential's identity (else
/// `unknown`), with the value as sent kept in `fromRaw`.
pub(super) fn shown_sender(from: ChatterFrom<'_>, owner_name: impl FnOnce() -> String) -> ShownSender {
    match from {
        ChatterFrom::Owner(raw) => {
            let t = raw.trim();
            if is_owner_default_sender(t) {
                ShownSender { from: owner_name(), raw: Some(t.to_string()), kind: None, api_key_id: None }
            } else {
                ShownSender { from: t.to_string(), raw: None, kind: None, api_key_id: None }
            }
        }
        ChatterFrom::Server => {
            ShownSender { from: PRODUCT_NAME.to_string(), raw: Some(SERVER_SENDER.to_string()), kind: Some(AUTHOR_SYSTEM), api_key_id: None }
        }
        ChatterFrom::Caller { from, identity } => {
            let owner = owner_name();
            let reads_as_owner = |s: &str| is_owner_default_sender(s) || s.eq_ignore_ascii_case(owner.trim());
            let t = from.trim();
            if !reads_as_owner(t) {
                return ShownSender { from: t.to_string(), raw: None, kind: None, api_key_id: None };
            }
            let id = identity.trim();
            let shown = if reads_as_owner(id) { AUTHOR_UNKNOWN } else { id };
            ShownSender { from: shown.to_string(), raw: Some(t.to_string()), kind: None, api_key_id: None }
        }
        ChatterFrom::ApiKey { from, id } => ShownSender {
            from: api_key_label(from, id, &owner_name()),
            raw: Some(from.to_string()),
            kind: None,
            api_key_id: Some(id.to_string()),
        },
    }
}

/// The sender of a `/cli/workspace/msg` request, from its credential:
/// the owner token or an Owner login sends as the owner, with `from` as
/// typed; an agent's or a shell tab's passport as its stamped address; a
/// Member's or an Admin's login as its username (never the body's
/// `from`); a door that does not say who called as no one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MsgSender {
    Owner,
    /// A Member's or an Admin's login: its username.
    Login(String),
    /// A passport's stamped address, or empty for a door that does not
    /// say who called.
    Bound(String),
}

impl MsgSender {
    pub(crate) fn of(params: &HashMap<String, String>) -> Self {
        use crate::sidecar_routes::Caller;
        if crate::caller_workspace::principal_from_params(params).is_some() {
            return MsgSender::Bound(params.get("from").map(|s| s.trim().to_string()).unwrap_or_default());
        }
        match crate::workspace_sessions_routes::msg_caller(params) {
            Caller::Owner => MsgSender::Owner,
            Caller::Login { username } => {
                if matches!(k2_core::connect_users::role_for_user(&username), Some(k2_core::connect_users::Role::Owner)) {
                    MsgSender::Owner
                } else {
                    MsgSender::Login(username)
                }
            }
            _ => MsgSender::Bound(String::new()),
        }
    }

    /// The Chatter sender for a message sent as `from`.
    pub(crate) fn chatter<'a>(&'a self, from: &'a str) -> ChatterFrom<'a> {
        match self {
            MsgSender::Owner => ChatterFrom::Owner(from),
            MsgSender::Login(name) => ChatterFrom::Caller { from: name, identity: name },
            MsgSender::Bound(id) => ChatterFrom::Caller { from, identity: id },
        }
    }
}

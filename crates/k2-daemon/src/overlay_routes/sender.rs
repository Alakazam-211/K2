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

    /// What the line was sent as, for finding the sender's own mailbox.
    pub(super) fn sent(self) -> Option<&'a str> {
        match self {
            ChatterFrom::Owner(from) | ChatterFrom::Caller { from, .. } => Some(from),
            ChatterFrom::Server => None,
        }
    }
}

/// A Chatter line's sender as stored: `from` for people, the value as
/// sent when that differs (`fromRaw`), and `senderKind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShownSender {
    pub from: String,
    pub raw: Option<String>,
    pub kind: Option<&'static str>,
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
                ShownSender { from: owner_name(), raw: Some(t.to_string()), kind: None }
            } else {
                ShownSender { from: t.to_string(), raw: None, kind: None }
            }
        }
        ChatterFrom::Server => {
            ShownSender { from: PRODUCT_NAME.to_string(), raw: Some(SERVER_SENDER.to_string()), kind: Some(AUTHOR_SYSTEM) }
        }
        ChatterFrom::Caller { from, identity } => {
            let owner = owner_name();
            let reads_as_owner = |s: &str| is_owner_default_sender(s) || s.eq_ignore_ascii_case(owner.trim());
            let t = from.trim();
            if !reads_as_owner(t) {
                return ShownSender { from: t.to_string(), raw: None, kind: None };
            }
            let id = identity.trim();
            let shown = if reads_as_owner(id) { AUTHOR_UNKNOWN } else { id };
            ShownSender { from: shown.to_string(), raw: Some(t.to_string()), kind: None }
        }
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

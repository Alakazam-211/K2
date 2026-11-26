//! The owner's default sender: empty, `owner` or the reserved value the
//! CLI sends when it runs outside any session. A Thread post from it is
//! the room's (`unbound_overlay_from`); a Chatter line from it carries the
//! owner's display name. Neither shows the reserved value to a person.

/// The reserved default sender: what the CLI sends when it runs outside
/// any session and names no sender. A wire value, the same in every
/// brand; Thread and Chatter never show it to a person.
pub(super) const RESERVED_SENDER: &str = "k2";

/// `from` (trimmed) names no one but the owner's default: empty, the
/// reserved [`RESERVED_SENDER`] or `owner`, ASCII case-insensitive.
pub(super) fn is_owner_default_sender(trimmed: &str) -> bool {
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case(RESERVED_SENDER) || trimmed.eq_ignore_ascii_case("owner")
}

/// A Chatter line's sender as people see it, and the value as sent when
/// that differs. The owner's default ([`is_owner_default_sender`]) is the
/// owner's display name, the label an owner's Thread post carries, so the
/// reserved value never reaches a screen; the doc keeps the trimmed value
/// as sent in `fromRaw`. Any other sender (a workspace address, a Postal
/// address) is as sent.
pub(super) fn chatter_sender(from: &str, owner_name: impl FnOnce() -> String) -> (String, Option<String>) {
    let trimmed = from.trim();
    if is_owner_default_sender(trimmed) {
        (owner_name(), Some(trimmed.to_string()))
    } else {
        (trimmed.to_string(), None)
    }
}

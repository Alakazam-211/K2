use crate::brand::CLI_NAME;
use crate::product_name;

/// The longest App username (review 0.46.4: every card, note and audit
/// line shows it).
pub const USERNAME_MAX_LEN: usize = 64;

/// Normalize a skin username: lowercase, `^[a-z0-9_-]{2,64}$`.
/// Do **not** accept `@` here — platform `--name` shares this charset.
pub fn normalize_username(raw: &str) -> Result<String, String> {
    let lowered = raw.trim().to_ascii_lowercase();
    if lowered.len() < 2 {
        return Err("username must be at least 2 characters".to_string());
    }
    if lowered.len() > USERNAME_MAX_LEN {
        return Err(format!("username must be at most {USERNAME_MAX_LEN} characters"));
    }
    if !lowered
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err("username may contain only lowercase letters, digits, '_' and '-'".to_string());
    }
    Ok(lowered)
}

/// Trim + lowercase. Empty → `Ok(None)` (store NULL). Else
/// `^[^@\s]+@[^@\s]+\.[^@\s]+$` or `Err` (owner routes 400).
pub fn normalize_email(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let lowered = trimmed.to_ascii_lowercase();
    if email_shape_ok(&lowered) {
        Ok(Some(lowered))
    } else {
        Err("invalid email".to_string())
    }
}

/// `^[^@\s]+@[^@\s]+\.[^@\s]+$` without a regex crate.
fn email_shape_ok(s: &str) -> bool {
    if s.chars().any(|c| c.is_whitespace()) {
        return false;
    }
    let mut parts = s.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || local.is_empty() || domain.is_empty() {
        return false;
    }
    let Some(dot) = domain.find('.') else {
        return false;
    };
    let host = &domain[..dot];
    let rest = &domain[dot + 1..];
    !host.is_empty() && !rest.is_empty()
}

pub(super) fn presented_looks_like_email(raw: &str) -> bool {
    raw.contains('@')
}

/// Nested label of the App (Skin) front door (`https://skin.<sub>.k2.dev`).
/// The skin door registers it itself (`skin_door::register_nested`); it
/// is in [`RESERVED_NESTED_LABELS`] so no workspace can claim it.
pub const RESERVED_NESTED_LABEL: &str = "skin";

/// Nested label of the future K2 Meet portal (`https://meet.<sub>.k2.dev`).
pub const MEET_NESTED_LABEL: &str = "meet";

/// Nested label of the future Sew chat web client (`https://chat.<sub>.k2.dev`).
pub const CHAT_NESTED_LABEL: &str = "chat";

/// Nested label of the future browser webmail front-end
/// (`https://mail.<sub>.k2.dev`). Web only, through the tunnel: it is
/// never a mail-server name (MX/SMTP/IMAP live on the client's own
/// delegated domain).
pub const MAIL_NESTED_LABEL: &str = "mail";

/// One box-level nested label that no workspace, user or agent may claim
/// as a publish / subdomain target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservedNestedLabel {
    pub label: &'static str,
    /// Short purpose, used in the refusal (`reserved for K2 Meet ...`).
    pub purpose: &'static str,
    /// `true` = a row that already used this name before it was reserved
    /// keeps working (start / stop / rm / re-run of that same row). Only
    /// NEW claims and points are refused. `skin` was reserved before any
    /// row could hold it, so it stays strict.
    pub grandfathered: bool,
}

/// Every reserved nested label. Box-level front doors register these
/// themselves through the same path the skin door uses
/// (`skin_door::register_nested`: control-plane create/point with the
/// box's tunnel token), never through the user publish / subdomain
/// routes. A future Sew door registers `meet` and `chat` that way.
pub const RESERVED_NESTED_LABELS: &[ReservedNestedLabel] = &[
    ReservedNestedLabel {
        label: RESERVED_NESTED_LABEL,
        purpose: "the App front door",
        grandfathered: false,
    },
    ReservedNestedLabel {
        label: MEET_NESTED_LABEL,
        purpose: concat!(product_name!(), " Meet (meet.<box>.k2.dev)"),
        grandfathered: true,
    },
    ReservedNestedLabel {
        label: CHAT_NESTED_LABEL,
        purpose: concat!(product_name!(), " chat (chat.<box>.k2.dev)"),
        grandfathered: true,
    },
    ReservedNestedLabel {
        label: MAIL_NESTED_LABEL,
        purpose: concat!(product_name!(), " webmail (mail.<box>.k2.dev)"),
        grandfathered: true,
    },
    ReservedNestedLabel {
        label: VOICE_NESTED_LABEL,
        purpose: concat!(product_name!(), " chat voice (voice.<box>.k2.dev)"),
        grandfathered: true,
    },
    ReservedNestedLabel {
        label: TURN_NESTED_LABEL,
        purpose: concat!(product_name!(), " chat voice relay (TURN)"),
        grandfathered: true,
    },
];

/// Sew voice signalling (`voice.<box>.k2.dev` → sew-media's loopback
/// 7880), registered box-level by the Sew supervisor (K13).
pub const VOICE_NESTED_LABEL: &str = "voice";
/// Kept from tenants: Sew's TURN host is the single label
/// `turn-<box>.k2.dev` (k2-connect turn mode), never a nested `turn.<box>`,
/// but a nested `turn` would read as it.
pub const TURN_NESTED_LABEL: &str = "turn";

/// The reserved entry for `name` (trimmed, case-insensitive), if any.
/// Exact match only: `meeting`, `chats`, `skins` are ordinary labels.
pub fn reserved_nested_label(name: &str) -> Option<&'static ReservedNestedLabel> {
    let n = name.trim();
    RESERVED_NESTED_LABELS
        .iter()
        .find(|r| n.eq_ignore_ascii_case(r.label))
}

pub fn is_reserved_nested_label(name: &str) -> bool {
    reserved_nested_label(name).is_some()
}

/// A reserved label whose pre-existing rows keep working (see
/// [`ReservedNestedLabel::grandfathered`]).
pub fn is_grandfathered_reserved_label(name: &str) -> bool {
    reserved_nested_label(name).is_some_and(|r| r.grandfathered)
}

pub fn reserved_nested_label_error(label: &str) -> String {
    let label = label.trim().to_ascii_lowercase();
    match reserved_nested_label(&label) {
        Some(r) if r.label != RESERVED_NESTED_LABEL => format!(
            "reserved_label: '{label}' is reserved for {}. Pick another nested label.",
            r.purpose
        ),
        // `skin` (and any non-reserved caller misuse) keeps the original text.
        _ => format!(
            "reserved_label: '{label}' is reserved. Pick another nested label for your UI ({CLI_NAME} study apps; leftover: {CLI_NAME} study skins)."
        ),
    }
}

/// `https://rosson.k2.dev` → `https://skin.rosson.k2.dev`. Idempotent if
/// the host already starts with `skin.`.
pub fn skin_url_from_public(public_url: &str) -> Option<String> {
    let rest = public_url.trim().trim_end_matches('/');
    let host = rest
        .strip_prefix("https://")
        .or_else(|| rest.strip_prefix("http://"))?;
    let host = host.split('/').next().unwrap_or(host).trim();
    if host.is_empty() {
        return None;
    }
    if host.starts_with("skin.") {
        return Some(format!("https://{host}"));
    }
    Some(format!("https://skin.{host}"))
}

/// Why no new login may take this name, whoever makes it (the owner
/// too; GitHub #68), as the refusal's text; `None` when it is free. A
/// guest's name is most of what a Thread or a terminal shows of who spoke,
/// so it may not be one of [`super::creators::RESERVED_WORDS`] or the
/// handle (or a former handle) of a workspace on this box: a guest named
/// after an agent reads as that agent. Case and spaces don't matter (`Sales `, `sales`).
/// `own_login_of`: the workspace (`projects.id`) whose agent this login is
/// (a hire's App login, named after the agent's handle and marked as that
/// agent's), whose handle it may take. With no main database (a tool, not
/// the daemon; in a test build, no scoped test database) only the words
/// are checked.
pub fn reserved_for_everyone(username: &str, own_login_of: Option<&str>) -> Option<String> {
    let u = username.trim().to_ascii_lowercase();
    if super::creators::RESERVED_WORDS.contains(&u.as_str()) {
        return Some(format!("{}: '{u}' is a reserved name ({}): pick another", super::creators::NAME_RESERVED, super::creators::RESERVED_WORDS.join(", ")));
    }
    // Test builds read only a test's own scoped database: the binary-wide
    // test database holds every other test's workspaces, so a guest name
    // could collide with one by test order.
    #[cfg(any(test, feature = "test-util"))]
    let db = crate::db::scoped_handle_for_test();
    #[cfg(not(any(test, feature = "test-util")))]
    let db = crate::db::try_shared();
    let workspace = db?.read(|c| crate::workspace::handle::handle_collision_owner(c, &u, own_login_of))?;
    Some(format!(
        "{}: '{u}' is the handle of the workspace '{workspace}', so a login named that would read as its agent: pick another",
        super::creators::NAME_RESERVED
    ))
}

/// Every name [`reserved_for_everyone`] refuses (with no `own_login_of`),
/// lower-cased and read at once, for a batch that checks many names while
/// the skin store is locked (the Supabase user import): the words, and
/// every live or former workspace handle. The same database rule as
/// [`reserved_for_everyone`] (a test build reads its scoped database only).
pub fn names_reserved_for_everyone() -> std::collections::HashSet<String> {
    let mut out: std::collections::HashSet<String> = super::creators::RESERVED_WORDS.iter().map(|w| w.to_string()).collect();
    #[cfg(any(test, feature = "test-util"))]
    let db = crate::db::scoped_handle_for_test();
    #[cfg(not(any(test, feature = "test-util")))]
    let db = crate::db::try_shared();
    if let Some(db) = db {
        db.read(|c| {
            for sql in ["SELECT handle FROM projects WHERE handle IS NOT NULL", "SELECT alias FROM project_handle_aliases"] {
                if let Ok(mut st) = c.prepare(sql) {
                    if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) {
                        out.extend(rows.flatten().map(|h| h.trim().to_ascii_lowercase()).filter(|h| !h.is_empty()));
                    }
                }
            }
        });
    }
    out
}

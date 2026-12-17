//! Routes reserved for direct person actions (`BADGE_ROUTES`): never offered
//! on a one-off request card (`request.once`).
//!
//! [`FAMILIES`] are the route families where such routes live. Every route
//! in them that changes something is in this list or in [`OTHER_ROUTES`]; a
//! new one fails the test below until someone says which it is.

use k2_core::permission::catalog::WallMethod;

use super::generic::{Never, NeverKind, NeverMatch};

const fn badge(path: &'static str, reason: &'static str) -> Never {
    Never { audit: "S-6", kind: NeverKind::PersonsOwn, matches: NeverMatch::Exact { path, method: WallMethod::Post }, reason }
}

const START: &str = "It would start a session or terminal as the person who allows it. Start your own with your terminal or sidecar commands.";
const TYPE: &str = "It would type into or stop a terminal as the person who allows it. Message that agent instead.";
const DECIDE: &str = "Whether a folder is trusted is a person's decision, on its own card: ask with your workspace trust command.";
const ADMIN: &str = "What the admin agent may do and answer is a person's own to set, never on an agent's card.";
const SIGN_IN: &str = "A person's password and sign-in are their own, never on an agent's card.";

pub(crate) const BADGE_ROUTES: &[Never] = &[
    badge("/cli/admin-agent/answer", ADMIN),
    badge("/cli/admin-agent/beta", ADMIN),
    badge("/cli/admin-agent/hire", ADMIN),
    badge("/cli/admin-agent/pause", ADMIN),
    badge("/cli/admin-agent/policy/propose", ADMIN),
    badge("/cli/admin-agent/refresh", ADMIN),
    badge("/cli/admin-agent/release", ADMIN),
    badge("/cli/admin-agent/retire", ADMIN),
    badge("/cli/admin-agent/rules/edit", ADMIN),
    badge("/cli/admin-agent/set", ADMIN),
    badge("/cli/admin-agent/setup", ADMIN),
    badge("/cli/admin-agent/switch", ADMIN),
    badge("/cli/admin-agent/undo", ADMIN),
    badge("/cli/folder-trust/decide", DECIDE),
    badge("/cli/folder-trust/forget", DECIDE),
    badge("/cli/folder-trust/reset", DECIDE),
    badge("/cli/sessions/open", START),
    badge("/cli/sessions/v2/close", TYPE),
    badge("/cli/sessions/v2/refresh", START),
    badge("/cli/sessions/v2/spawn", START),
    badge("/cli/terminal/create", START),
    badge("/cli/terminal/kill", TYPE),
    badge("/cli/terminal/kill-foreground", TYPE),
    badge("/cli/terminal/lifecycle-write", TYPE),
    badge("/cli/terminal/send-message", TYPE),
    badge("/cli/terminal/spawn", START),
    badge("/cli/terminal/spawn-background", START),
    badge("/cli/terminal/write", TYPE),
    badge("/cli/users/set-password", SIGN_IN),
];

/// The route families [`BADGE_ROUTES`] covers.
#[cfg(test)]
const FAMILIES: &[&str] = &["/cli/admin-agent/", "/cli/folder-trust/", "/cli/remote-session/", "/cli/sessions/", "/cli/terminal/", "/cli/users/"];

/// The families' other routes that change something, and why each may be a
/// card (or has its own row elsewhere).
#[cfg(test)]
const OTHER_ROUTES: &[(&str, &str)] = &[
    ("/cli/folder-trust/request", "asks; a person decides on its card"),
    ("/cli/folder-trust/status", "reads"),
    ("/cli/remote-session/disable", "narrows: ends remote shells"),
    ("/cli/remote-session/enable", "a server switch a person turns on"),
    ("/cli/remote-session/grant", "never: its own row (a one-time token)"),
    ("/cli/remote-session/revoke", "narrows: ends a grant"),
    ("/cli/users/reset-link", "has its own answer (it hands back a link)"),
    ("/cli/remote-session/shell/spawn", "has its own answer (a one-time token from the machine's owner)"),
    ("/cli/sessions/label", "a tab's name"),
    ("/cli/sessions/main/set", "which conversation is the main one"),
    ("/cli/sessions/model", "a session's model"),
    ("/cli/sessions/resize", "a window size"),
    ("/cli/terminal/log", "a log line"),
    ("/cli/terminal/pin-size", "a window size"),
    ("/cli/terminal/resize", "a window size"),
    ("/cli/terminal/scroll", "a view's scroll"),
    ("/cli/terminal/set-focus", "a view's focus"),
    ("/cli/users/add", "never: its own row"),
    ("/cli/users/claim-first-owner", "never: its own row"),
    ("/cli/users/policy", "a server setting"),
    ("/cli/users/remove", "a person's list, shown whole on the card"),
    ("/cli/users/set-can-clone", "a person's list, shown whole on the card"),
    ("/cli/users/set-disabled", "a person's list, shown whole on the card"),
    ("/cli/users/set-role", "never: its own row"),
    ("/cli/users/set-shares", "a person's list, shown whole on the card"),
    ("/cli/users/unlock", "a person's list, shown whole on the card"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every route of the families that changes something is classified, and
    /// every row names a route.
    #[test]
    fn every_route_that_could_act_with_a_persons_badge_is_classified() {
        let routes = crate::routes::route_policy::ROUTES;
        let listed = |p: &str| BADGE_ROUTES.iter().any(|n| matches!(n.matches, NeverMatch::Exact { path, .. } if path == p));
        let other = |p: &str| OTHER_ROUTES.iter().any(|(o, _)| *o == p);
        let open: Vec<&str> = routes
            .iter()
            .filter(|r| r.post.is_some() && FAMILIES.iter().any(|f| r.path.starts_with(f)))
            .map(|r| r.path)
            .filter(|p| listed(p) == other(p))
            .collect();
        assert!(open.is_empty(), "say whether each acts with a person's badge (BADGE_ROUTES or OTHER_ROUTES): {open:?}");
        for p in OTHER_ROUTES.iter().map(|(p, _)| *p).chain(BADGE_ROUTES.iter().map(|n| match n.matches {
            NeverMatch::Exact { path, .. } => path,
            _ => unreachable!("exact rows only"),
        })) {
            assert!(routes.iter().any(|r| r.path == p && r.post.is_some()), "{p} names no route");
        }
    }
}

//! The routes a node is told in its Welcome (`Welcome.routes`): the ones
//! stored for it, kept in step with the names this server holds now.
//!
//! A node keeps them on disk and dials them first after a restart
//! (k2-node's `learned_routes`), so a server that moves its name from
//! `<label>.k2.dev` to `<label>.k5.dev` takes its nodes along with no new
//! enrolment: each Welcome after the move names `https://<label>.k5.dev`.
//! The node trusts the server by the key it pinned, never by a route.
//!
//! Rules ([`welcome_routes`]): the stored routes first, as the person or
//! the enrolment set them (a LAN door stays first); then `https://<name>`
//! for each name this server holds (primary first) not among them. With a
//! names list held, a stored route to this server's own label under one of
//! our zones that the list no longer holds (its k2.dev name after a move
//! completed) is left out, so nodes stop dialing a name that may lapse;
//! never when that would leave no route at all.

/// The routes for a Welcome: `stored` (in order), then `https://<h>` for
/// each of `held` not already there. `names_held`: `held` is the control
/// plane's names list (not a name built from the label), so a stored route
/// under one of our zones for one of `held`'s labels that `held` lacks is
/// dropped.
pub fn welcome_routes(stored: &[String], held: &[String], names_held: bool) -> Vec<String> {
    let host_of = |r: &str| -> String {
        let rest = r.split_once("://").map_or(r, |(_, x)| x);
        rest.split(['/', '?', '#']).next().unwrap_or(rest).split(':').next().unwrap_or("").to_ascii_lowercase()
    };
    let held_hosts: Vec<String> = held.iter().map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase()).filter(|h| !h.is_empty()).collect();
    let held_labels: Vec<String> = held_hosts
        .iter()
        .filter(|h| crate::hosts::box_zone_suffix_of(h).is_some())
        .map(|h| crate::hosts::split_box_label(h).0.to_string())
        .collect();
    let gone = |r: &str| {
        let h = host_of(r);
        names_held
            && crate::hosts::box_zone_suffix_of(&h).is_some()
            && held_labels.iter().any(|l| l == crate::hosts::split_box_label(&h).0)
            && !held_hosts.contains(&h)
    };
    let mut out: Vec<String> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    for r in stored {
        if gone(r) {
            dropped.push(r.clone());
        } else if !out.contains(r) {
            out.push(r.clone());
        }
    }
    for h in &held_hosts {
        if !out.iter().any(|r| host_of(r) == *h) {
            out.push(format!("https://{h}"));
        }
    }
    if out.is_empty() {
        out = dropped;
    }
    out
}

/// [`welcome_routes`] for this box: its names now (`tunnel::names::hosts`,
/// the stored list loaded first), none when it has no K2 Connect name.
pub fn for_this_box(stored: &[String]) -> Vec<String> {
    crate::tunnel::names::ensure_loaded();
    let Ok(cfg) = crate::tunnel::config::load_without_token() else {
        return stored.to_vec();
    };
    let label = cfg.subdomain.trim().to_string();
    if label.is_empty() {
        return stored.to_vec();
    }
    let held = if label.contains('.') { vec![label.clone()] } else { crate::tunnel::names::hosts(&cfg, &label) };
    // Only the control plane's list in force (the names switch on) says a
    // name is no longer held; a built name, or a full name in tunnel.json,
    // drops nothing.
    let names_held = !label.contains('.')
        && crate::tunnel::names::mode_for(&cfg) == crate::tunnel::names::Mode::On
        && crate::tunnel::names::current().is_some();
    welcome_routes(stored, &held, names_held)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|x| x.to_string()).collect()
    }

    /// Before the move (k2.dev held, k5.dev too in the overlap): the stored
    /// routes, then the new name. Nothing is dropped.
    #[test]
    fn a_new_name_is_added_after_the_stored_routes() {
        if !crate::brand::IS_OURS {
            // A brand that isn't ours has neither of our zones among its box zones.
            return;
        }
        let stored = v(&["http://192.0.2.10:38471", "https://box.k2.dev"]);
        assert_eq!(
            welcome_routes(&stored, &v(&["box.k5.dev", "box.k2.dev"]), true),
            v(&["http://192.0.2.10:38471", "https://box.k2.dev", "https://box.k5.dev"])
        );
        assert_eq!(welcome_routes(&stored, &v(&["box.k2.dev"]), true), stored, "nothing new: as stored");
        assert_eq!(welcome_routes(&stored, &[], false), stored, "no name: as stored");
    }

    /// After the move (only k5.dev held): the k2.dev route to this box's
    /// own label is dropped; a route to another label, a LAN door and a
    /// name outside our zones stay. Without a names list nothing drops.
    #[test]
    fn a_name_no_longer_held_is_dropped() {
        if !crate::brand::IS_OURS {
            // A brand that isn't ours has neither of our zones among its box zones.
            return;
        }
        let stored = v(&["https://box.k2.dev", "http://192.0.2.10:38471", "https://other.k2.dev", "https://ci.example.com"]);
        assert_eq!(
            welcome_routes(&stored, &v(&["box.k5.dev"]), true),
            v(&["http://192.0.2.10:38471", "https://other.k2.dev", "https://ci.example.com", "https://box.k5.dev"])
        );
        assert_eq!(
            welcome_routes(&stored, &v(&["box.k5.dev"]), false),
            v(&["https://box.k2.dev", "http://192.0.2.10:38471", "https://other.k2.dev", "https://ci.example.com", "https://box.k5.dev"]),
            "a name built from the label is not the control plane's list: nothing dropped"
        );
        assert_eq!(welcome_routes(&v(&["https://BOX.K2.DEV:443/"]), &v(&["box.k5.dev"]), true), v(&["https://box.k5.dev"]));
    }

    /// A held name already stored (any spelling of its host) is not added
    /// twice; duplicates in the stored list collapse.
    #[test]
    fn no_route_twice() {
        if !crate::brand::IS_OURS {
            // A brand that isn't ours has neither of our zones among its box zones.
            return;
        }
        let stored = v(&["https://box.k5.dev:443", "https://box.k5.dev:443"]);
        assert_eq!(welcome_routes(&stored, &v(&["box.k5.dev"]), true), v(&["https://box.k5.dev:443"]));
    }
}

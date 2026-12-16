//! The zone a server that kept K2's home is named under while it holds no
//! names list yet.
//!
//! A headless server moved in place from K2 to K5 keeps K2's home
//! (`k5_bridge::home_choice::HomeChoice::Kept`): its tunnel name, its
//! certificate and its `tunnel.json` are K2's, under our first zone
//! ([`crate::hosts::FIRST_ZONE`]). Many such servers have no stored names
//! list (`tunnel-names.json` is written only once the control plane's relay
//! list answered with names), and K5's first boot checks the certificate
//! before the first relay refresh. With no list, the box's zone was the
//! build's platform zone, so the certificate K2 left (valid, for the box's
//! real name) looked wrong and was replaced by one for a name the box isn't
//! reached at. Until a names list says otherwise, such a box's zone is the
//! one K2 named it under.
//!
//! Never for a box that isn't a kept K2 home, and never once a names file
//! exists (its `primaryZone` rules, [`super::names`]).

/// Whether this process runs on a server's kept K2 home: no home override,
/// and the user home's choice is [`HomeChoice::Kept`]. Always false in a
/// build that carries no K2-to-K5 receive side (brand k2, a partner).
///
/// [`HomeChoice::Kept`]: crate::k5_bridge::home_choice::HomeChoice::Kept
pub fn kept_k2_home() -> bool {
    #[cfg(all(unix, k2_bridge_receive))]
    {
        use crate::k5_bridge::home_choice::{decide, HomeChoice};
        crate::paths::home_override().is_none() && crate::paths::home_dir().is_some_and(|h| decide(&h) == HomeChoice::Kept)
    }
    #[cfg(not(all(unix, k2_bridge_receive)))]
    {
        false
    }
}

/// The rule: a kept K2 home with no names file is under our first zone,
/// the one K2 named it under; anything else has no say here (`None`: the
/// names list's zone, else the build's).
pub fn unnamed_zone(kept_k2_home: bool, names_file_exists: bool) -> Option<&'static str> {
    (kept_k2_home && !names_file_exists).then_some(crate::hosts::FIRST_ZONE)
}

/// [`unnamed_zone`] over the facts on disk: [`kept_k2_home`] and whether
/// anything is at [`super::names::store_path`].
pub(crate) fn unnamed_zone_here() -> Option<&'static str> {
    let kept = kept_k2_home();
    // Only looked at on a kept home: elsewhere the answer is None anyway.
    unnamed_zone(kept, kept && std::fs::symlink_metadata(super::names::store_path()).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_kept_k2_home_with_no_names_file_is_under_the_first_zone() {
        assert_eq!(unnamed_zone(true, false), Some(crate::hosts::FIRST_ZONE));
        assert_eq!(unnamed_zone(true, true), None, "a names file rules");
        assert_eq!(unnamed_zone(false, false), None, "not a kept home: the build's zone");
        assert_eq!(unnamed_zone(false, true), None);
        assert!(crate::hosts::BOX_NAME_ZONES.contains(&crate::hosts::FIRST_ZONE) || !crate::brand::IS_OURS, "the first zone is one of ours in our brands");
    }
}

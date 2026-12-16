//! A node owner's name, across a move between our zones.
//!
//! An owner is named by its server's full name (`rosita.k2.dev`) in the
//! pinned roster key (`compute_owner_trust.owner_id`), the seats it offered
//! and its signed rosters, and by whatever a person wrote in `.k2/ci.toml`
//! (`[release] owner`). When that server moves its name to our other zone
//! (`rosita.k5.dev`) it is the same owner: the same roster key signs for
//! it. [`same_owner`] is the one comparison for that, and a pinned name
//! changes only by [`renamed_ok`]: the same label in another of the zones
//! a box may be named under, for the same pinned key (and the same paired
//! server where one is named), never another label.
//!
//! `.k2/ci.toml` may name the owner by its bare label (`rosita`), which
//! matches its name in any of those zones, so the file needs no edit when
//! the owner moves.

/// The label and zone suffix of `name` when it is `<label>.<zone>` for one
/// of the zones a box may be named under (`hosts::BOX_NAME_ZONES`: k2.dev
/// and k5.dev in our brands), lowercased; else None.
fn split(name: &str) -> Option<(String, &'static str)> {
    let n = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let suffix = crate::hosts::box_zone_suffix_of(&n)?;
    let label = n.strip_suffix(suffix)?.to_string();
    (!label.is_empty() && !label.contains('.')).then_some((label, suffix))
}

/// Whether `name` is a bare label (no dot, not empty).
fn bare(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && !n.contains('.')
}

/// Whether `a` and `b` name the same owner: the same name (case aside),
/// the same label under two of the box zones (`rosita.k2.dev` and
/// `rosita.k5.dev`), or a bare label and that label under one of them
/// (`rosita` and `rosita.k5.dev`).
pub fn same_owner(a: &str, b: &str) -> bool {
    let (x, y) = (a.trim().trim_end_matches('.'), b.trim().trim_end_matches('.'));
    if x.is_empty() || y.is_empty() {
        return false;
    }
    if x.eq_ignore_ascii_case(y) {
        return true;
    }
    match (split(x), split(y)) {
        (Some((l1, _)), Some((l2, _))) => l1 == l2,
        (Some((l, _)), None) if bare(y) => l == y.to_ascii_lowercase(),
        (None, Some((l, _))) if bare(x) => l == x.to_ascii_lowercase(),
        _ => false,
    }
}

/// Whether a pinned owner name `pinned` may become `new` for the same
/// pinned roster key: only the same label moved between the box zones
/// (both full names; never a bare label, never another label).
pub fn renamed_ok(pinned: &str, new: &str) -> bool {
    // Never onto a k2.dev name once k2.dev's trust has ended.
    if crate::hosts::names_k2_dev(new) && !crate::hosts::k2_dev_trusted_now() {
        return false;
    }
    match (split(pinned), split(new)) {
        (Some((l1, z1)), Some((l2, z2))) => l1 == l2 && z1 != z2,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_owner_across_our_zones() {
        if !crate::brand::IS_OURS {
            // A brand that isn't ours has one box zone: only equal names match.
            assert!(same_owner("a.x", "A.X"));
            return;
        }
        assert!(same_owner("rosita.k2.dev", "rosita.k2.dev"));
        assert!(same_owner("rosita.k2.dev", "ROSITA.K5.DEV"));
        assert!(same_owner("rosita", "rosita.k5.dev"));
        assert!(same_owner("rosita.k2.dev", "rosita"));
        assert!(same_owner("rosita", "Rosita"));
        assert!(!same_owner("rosita.k2.dev", "other.k5.dev"));
        assert!(!same_owner("rosita", "other.k2.dev"));
        assert!(!same_owner("rosita.example.com", "rosita.k2.dev"), "a name outside the box zones is only itself");
        assert!(!same_owner("a.rosita.k2.dev", "rosita.k2.dev"));
        assert!(!same_owner("", "rosita"));
    }

    #[test]
    fn a_pinned_name_moves_only_to_the_same_label_in_another_zone() {
        // A fixed day before k2.dev's trust ends, never today's clock.
        let _clock = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
        if !crate::brand::IS_OURS {
            assert!(!renamed_ok("a.x", "a.y"));
            return;
        }
        assert!(renamed_ok("rosita.k2.dev", "rosita.k5.dev"));
        assert!(renamed_ok("rosita.k5.dev", "rosita.k2.dev"));
        assert!(!renamed_ok("rosita.k2.dev", "rosita.k2.dev"), "the same name is no rename");
        assert!(!renamed_ok("rosita.k2.dev", "other.k5.dev"));
        assert!(!renamed_ok("rosita.k2.dev", "rosita"), "never to a bare label");
        assert!(!renamed_ok("rosita.k2.dev", "rosita.example.com"));
        let _now = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, crate::hosts::K2_DEV_TRUST_ENDS_UNIX.to_string());
        assert!(!renamed_ok("rosita.k5.dev", "rosita.k2.dev"), "never onto k2.dev after its trust ends");
        assert!(renamed_ok("rosita.k2.dev", "rosita.k5.dev"));
    }
}

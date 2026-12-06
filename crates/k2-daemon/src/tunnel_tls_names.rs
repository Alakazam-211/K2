//! The E2E listener's name check (multi-zone A4a): which SNI names this
//! box answers for.
//!
//! - **Switch off, or no names list:** today's rule,
//!   [`crate::tunnel_tls_listener::outside_k2_dev`]: any name in k2.dev is
//!   let in, anything else is closed unless it is a live custom App name.
//! - **Switch on, with a list:** only this box's own names and names under
//!   them, exactly, with a dot boundary. Another box's label in the same
//!   zone (`bob.partner.example` on `alice`'s box) is closed like any name
//!   that is not this box's, and so is a look-alike (`xalice.partner.example`).
//! - **Shadow:** both run, today's answer is used, a disagreement is logged.
//!
//! This checks the host against the names list only. Which certificate a
//! name is served with is the certificate step's (A3).

use k2_core::tunnel::names::{self, HostView};

/// A non-empty SNI that is neither one of this box's names nor under one.
/// Read on every handshake and every connection: the switch comes from
/// [`names::host_view`] (cached briefly), the list from memory.
pub(crate) fn outside_own_names(sni: &str) -> bool {
    outside_own_names_in(&names::host_view(), sni)
}

/// [`outside_own_names`] for a given view.
pub(crate) fn outside_own_names_in(view: &HostView, sni: &str) -> bool {
    view.decide(
        "e2e door outside",
        sni,
        || crate::tunnel_tls_listener::outside_k2_dev(sni),
        |own| {
            let h = sni.trim().trim_end_matches('.').to_ascii_lowercase();
            !h.is_empty() && !own.iter().any(|n| names::is_or_under(&h, n))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::tunnel::names::Mode;

    fn view(mode: Mode, listed: Option<&[&str]>) -> HostView {
        HostView { mode, listed: listed.map(|l| l.iter().map(|s| s.to_string()).collect()) }
    }

    const ALICE: &[&str] = &["alice.partner.example", "alice.k2.dev"];

    /// Switch off, or no list: exactly today's k2.dev rule, whatever the
    /// list says.
    #[test]
    fn off_or_no_list_is_todays_rule() {
        for v in [view(Mode::Off, Some(ALICE)), view(Mode::Off, None), view(Mode::On, None), view(Mode::Shadow, None)] {
            for sni in ["", "alice.k2.dev", "x.alice.k2.dev", "bob.k2.dev", "K2.DEV.", "alice.partner.example", "evil.example", "k2.dev.evil.example"] {
                assert_eq!(
                    outside_own_names_in(&v, sni),
                    crate::tunnel_tls_listener::outside_k2_dev(sni),
                    "{v:?} {sni:?}"
                );
            }
        }
    }

    /// On, with a list: the box's names and names under them, any zone.
    #[test]
    fn on_lets_in_the_boxs_own_names_and_names_under_them() {
        let v = view(Mode::On, Some(ALICE));
        for sni in ["alice.partner.example", "x.alice.partner.example", "a.b.alice.partner.example", "ALICE.Partner.Example.", "alice.k2.dev", "x.alice.k2.dev", ""] {
            assert!(!outside_own_names_in(&v, sni), "{sni:?} is this box's");
        }
    }

    /// On, with a list: another box's label in the same zone is closed
    /// (a required test), and so is a name that only ends like ours.
    /// A suffix match is not a match.
    #[test]
    fn on_closes_another_boxs_label_and_look_alikes() {
        let v = view(Mode::On, Some(ALICE));
        for sni in [
            "bob.partner.example",
            "x.bob.partner.example",
            "partner.example",
            "xalice.partner.example",
            "alice.partner.example.evil.example",
            "bob.k2.dev",
            "k2.dev",
            "evil.example",
        ] {
            assert!(outside_own_names_in(&v, sni), "{sni:?} is not this box's");
        }
    }

    /// Shadow: today's answer is used even where the list disagrees.
    #[test]
    fn shadow_uses_todays_answer() {
        let v = view(Mode::Shadow, Some(ALICE));
        // Today's rule is the box zone's (k2.dev in brand k2, k5.dev in
        // brand k5): another box's name there is let in.
        let bob = k2_core::hosts::box_host("bob");
        assert!(!outside_own_names_in(&v, &bob), "today: any {} name is let in", k2_core::hosts::ZONE);
        assert!(outside_own_names_in(&v, "alice.partner.example"), "today: not a box zone name");
    }
}

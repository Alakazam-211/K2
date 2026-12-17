//! Which pinned Sew releases change the systemd units Sew generates, and
//! whether an upgrade crosses one ([`units_change`]).

use super::version_cmp;

/// The pinned releases whose generated systemd units differ from the release
/// pinned before them (what `sew install --print-units` writes), oldest first.
/// An upgrade that crosses one runs the NEW binary's `sew install
/// --reconfigure` before `sew upgrade` swaps and restarts `sew`, so the new
/// units apply with that one restart and never need a second one (the root
/// helper's `engine sew upgrade`, protocol 20, `namespaces.sewunitsreconf`).
/// Sew writes the units; K2 only says when to ask it.
/// - 0.11.7: sew.service's hardening drop-in gains `SystemCallFilter=seccomp`
///   against 0.11.5's (the image worker's own filter); every other generated
///   file is byte-identical to 0.11.5's (Sew's unit note for 0.11.7).
pub const SEW_UNITS_CHANGED: &[&str] = &["0.11.7"];

#[cfg(feature = "test-signer")]
thread_local! {
    static UNITS_CHANGED_FOR_TEST: std::cell::Cell<Option<&'static [&'static str]>> = const { std::cell::Cell::new(None) };
}

/// Tests (`test-signer` builds only): run `f` with `table` as this thread's
/// [`SEW_UNITS_CHANGED`], so the fixture releases can show both an upgrade
/// whose units change and one whose units don't.
#[cfg(feature = "test-signer")]
pub fn with_units_changed<T>(table: &'static [&'static str], f: impl FnOnce() -> T) -> T {
    let before = UNITS_CHANGED_FOR_TEST.with(|c| c.replace(Some(table)));
    let out = f();
    UNITS_CHANGED_FOR_TEST.with(|c| c.set(before));
    out
}

/// The table [`units_change`] reads.
fn units_changed_table() -> &'static [&'static str] {
    #[cfg(feature = "test-signer")]
    if let Some(t) = UNITS_CHANGED_FOR_TEST.with(|c| c.get()) {
        return t;
    }
    SEW_UNITS_CHANGED
}

/// Whether an upgrade from `from` to `to` crosses a release whose units
/// changed: some `v` in the table with `from < v <= to`, by number.
pub fn units_change_in(table: &[&str], from: &str, to: &str) -> bool {
    use std::cmp::Ordering::{Greater, Less};
    table.iter().any(|v| version_cmp(from, v) == Some(Less) && version_cmp(v, to) != Some(Greater))
}

/// [`units_change_in`] over this build's table.
pub fn units_change(from: &str, to: &str) -> bool {
    units_change_in(units_changed_table(), from, to)
}

#[cfg(test)]
mod tests {
    use super::super::{release_is_pinned, SEW_RELEASES};
    use super::*;

    /// Sew 0.11.7's units differ from 0.11.5's (one hardening line), so an
    /// upgrade that crosses 0.11.7 reconfigures; one that doesn't, or a
    /// downgrade, or a version that isn't a plain release, never does. Every
    /// row is a release K2 pins.
    #[test]
    fn the_units_table_names_0_11_7_and_only_an_upgrade_across_it_reconfigures() {
        assert_eq!(SEW_UNITS_CHANGED, ["0.11.7"]);
        for v in SEW_UNITS_CHANGED {
            assert!(SEW_RELEASES.iter().any(|r| r.version == *v && release_is_pinned(r)), "{v} is a pinned release");
        }
        let t = SEW_UNITS_CHANGED;
        for (from, to, want) in [
            ("0.11.5", "0.11.7", true),
            ("0.10.6", "0.11.7", true),
            ("0.11.4", "0.11.5", false),
            ("0.11.7", "0.11.7", false),
            ("0.11.7", "0.11.9", false),
            ("0.11.9", "0.11.11", false),
            ("0.11.7", "0.11.11", false),
            ("0.11.7", "0.11.5", false),
            ("0.11.5", "0.11.9", true),
            ("0.11.5", "0.11.11", true),
            ("not-a-version", "0.11.7", false),
        ] {
            assert_eq!(units_change_in(t, from, to), want, "{from} -> {to}");
        }
        assert!(!units_change_in(&[], "0.11.5", "0.11.7"), "an empty table never reconfigures");
    }
}

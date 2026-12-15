//! A box that holds a names list, for the tests of the paths that build or
//! check this box's own names (`k2_core::tunnel::own_names`): a K5 server
//! that kept `<label>.k2.dev`, one on k5.dev, one served in both.

#![cfg(test)]

use k2_core::tunnel::names::{self, ApplyOutcome};

/// Our two zones (k2.dev, k5.dev), from the hosts module.
pub(crate) fn our_zones() -> [&'static str; 2] {
    [k2_core::hosts::ZONES[0], k2_core::hosts::ZONES[1]]
}

/// The zone of ours this build does not name its boxes under: k2.dev in
/// brand k5 (a box that kept its k2.dev name), k5.dev in brand k2. `None`
/// in a brand that isn't ours, which takes no names in our zones.
pub(crate) fn other_zone() -> Option<&'static str> {
    if !k2_core::brand::IS_OURS {
        return None;
    }
    our_zones().into_iter().find(|z| *z != k2_core::hosts::ZONE)
}

/// A temp home paired as `label` that holds a names list naming the box in
/// each of `zones`, the first one primary. The names are forgotten and the
/// home removed on drop.
pub(crate) struct HeldBox {
    cfg: k2_core::tunnel::config::TunnelConfig,
    _home: crate::test_support::TempHome,
}

impl HeldBox {
    /// Paired as `label`, no list held.
    pub(crate) fn paired(label: &str) -> Self {
        let home = crate::test_support::TempHome::new();
        names::reset_for_test();
        let cfg = k2_core::tunnel::config::TunnelConfig {
            token: format!("k2c_held_{label}"),
            subdomain: label.to_string(),
            ..Default::default()
        };
        k2_core::tunnel::config::save(&cfg).expect("save tunnel.json");
        HeldBox { cfg, _home: home }
    }

    /// Hold a list naming `label` in `zones` (version `v`).
    pub(crate) fn hold(&self, label: &str, zones: &[&str], v: u64) {
        hold_with(&self.cfg, label, zones, v);
    }
}

/// Hold a list naming `label` in `zones` (the first primary, version `v`)
/// for the tunnel.json already in the test's temp home. The caller holds
/// the temp home and calls `names::reset_for_test()` when done.
pub(crate) fn hold_here(label: &str, zones: &[&str], v: u64) {
    let cfg = k2_core::tunnel::config::load().expect("the test's tunnel.json");
    hold_with(&cfg, label, zones, v);
}

fn hold_with(cfg: &k2_core::tunnel::config::TunnelConfig, label: &str, zones: &[&str], v: u64) {
    let entries: Vec<String> = zones
        .iter()
        .map(|z| format!(r#"{{"zone":"{z}","fqdn":"{label}.{z}","features":{{"e2e":true,"voice":true}}}}"#))
        .collect();
    let body = format!(
        r#"{{"names":[{}],"primaryZone":"{}","namesVersion":{v},"namesStatus":"ok"}}"#,
        entries.join(","),
        zones[0]
    );
    assert_eq!(names::apply_json_for_test(&body, cfg), ApplyOutcome::Replaced, "hold {zones:?}");
}

impl Drop for HeldBox {
    fn drop(&mut self) {
        names::reset_for_test();
    }
}

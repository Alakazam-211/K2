//! This box's own names for the paths that build a name from its label or
//! ask whether a host is one of its own: hosted Apps' origins, the App
//! sign-in door's hosts, App invites and pairing, the private-site open
//! swap, Sew Voice, App domains, published services' URLs and the front
//! door.
//!
//! Those paths used to build `<label>.<the build's zone>` (k5.dev in brand
//! k5). A K5 server that kept its `<label>.k2.dev` name (a moved server, a
//! switched Mac) serves k2.dev, not k5.dev, so they read it from here:
//!
//! - **The primary name** is `<label>.<box zone>`
//!   ([`super::names::box_zone`]): the zone of the box's held names list
//!   when that is one of our platform zones (k2.dev or k5.dev), else the
//!   build's zone; in a brand that isn't ours, its own box zone. With no
//!   list held this is the build's name, byte for byte.
//! - **Every name** is the primary, then `<label>.<zone>` for each other
//!   zone a box's names may be under ([`crate::hosts::BOX_NAME_ZONES`])
//!   where the held list names the box by that label and the names switch
//!   is on (a box served in both of our zones). Never a zone the box isn't
//!   served in: a longer list must never widen what is let in.
//!
//! The stored list is loaded first ([`super::names::ensure_loaded`]), so a
//! name asked for before the first relay refresh follows the box's own
//! zone. Callers read [`OwnNames::of`] once at their edge and hand the
//! value to pure code, which tests drive with [`OwnNames::in_zones`].

use super::names::{self, Mode};

/// This box's names under one label, the primary first. Empty when the box
/// has no label (no K2 Connect).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OwnNames(Vec<String>);

impl OwnNames {
    /// The box's names under `label` as it is now (see the module doc).
    /// Reads the held names list (the stored one first, when none is held
    /// yet) and the `tunnel.json` switch; never the network.
    pub fn of(label: &str) -> OwnNames {
        names::ensure_loaded();
        let view = names::host_view();
        OwnNames::of_in(label, &names::box_zone(), view.mode, view.listed.as_deref())
    }

    /// [`of`](Self::of) on a given primary zone, switch and list (the held
    /// list's names, primary first; `None` with no list).
    pub fn of_in(label: &str, primary_zone: &str, mode: Mode, listed: Option<&[String]>) -> OwnNames {
        let label = norm(label);
        if label.is_empty() || primary_zone.is_empty() {
            return OwnNames::default();
        }
        let mut zones = vec![primary_zone];
        if let (Mode::On, Some(listed)) = (mode, listed) {
            for z in crate::hosts::BOX_NAME_ZONES {
                if !zones.contains(z) && listed.iter().any(|n| *n == format!("{label}.{z}")) {
                    zones.push(z);
                }
            }
        }
        OwnNames::in_zones(&label, &zones)
    }

    /// `<label>.<zone>` for each of `zones`, in order (tests, and callers
    /// that already know the zones).
    pub fn in_zones(label: &str, zones: &[&str]) -> OwnNames {
        let label = norm(label);
        if label.is_empty() {
            return OwnNames::default();
        }
        let mut out: Vec<String> = Vec::new();
        for z in zones {
            let n = format!("{label}.{}", norm(z));
            if !z.is_empty() && !out.contains(&n) {
                out.push(n);
            }
        }
        OwnNames(out)
    }

    /// The primary name (`None`: no label).
    pub fn primary(&self) -> Option<&str> {
        self.0.first().map(String::as_str)
    }

    /// Every name, the primary first.
    pub fn all(&self) -> &[String] {
        &self.0
    }

    /// Whether the box has no label (no names at all).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `<name>.<primary>`: a nested label's host under the primary name
    /// (`None`: no label, or an empty `name`). `name` is trimmed and
    /// lowercased.
    pub fn nested(&self, name: &str) -> Option<String> {
        let name = norm(name);
        if name.is_empty() {
            return None;
        }
        self.primary().map(|p| format!("{name}.{p}"))
    }

    /// `<name>.<n>` for every name `n`, the primary first.
    pub fn nested_all(&self, name: &str) -> Vec<String> {
        let name = norm(name);
        if name.is_empty() {
            return Vec::new();
        }
        self.0.iter().map(|n| format!("{name}.{n}")).collect()
    }

    /// Whether `host` (any case, a trailing dot and `:port` ignored) is one
    /// of the names.
    pub fn is_own(&self, host: &str) -> bool {
        let h = norm_host(host);
        self.0.contains(&h)
    }

    /// The non-empty label `host` (any case, a trailing dot and `:port`
    /// ignored) names under one of the names: `jobs` for
    /// `jobs.<label>.k2.dev` on a box served there, `a.b` for
    /// `a.b.<label>.<zone>`. `None` for a name itself and anything else.
    pub fn label_under(&self, host: &str) -> Option<String> {
        let h = norm_host(host);
        self.0.iter().find_map(|n| names::label_under(&h, n)).map(str::to_string)
    }

    /// Whether `host` is one of the names or a name under one.
    pub fn is_or_under(&self, host: &str) -> bool {
        self.is_own(host) || self.label_under(host).is_some()
    }
}

/// The box's primary name under `label` now ([`OwnNames::of`]).
pub fn primary(label: &str) -> Option<String> {
    OwnNames::of(label).primary().map(str::to_string)
}

fn norm(s: &str) -> String {
    s.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn norm_host(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    let h = match h.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name.to_string(),
        _ => h,
    };
    h.trim_end_matches('.').to_string()
}

#[cfg(test)]
#[path = "own_names_tests.rs"]
mod tests;

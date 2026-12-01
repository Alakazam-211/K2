//! Versions: the one comparison rule ([`compare_versions`]), and which
//! newer versions this daemon may take as an update (0.46.20, the last K2
//! release): never one of another product. 0.47.0 is K5, a new app
//! released from the same repo and signed with K2's own update keys; a K2
//! server reaches it through the handover (Upgrade to K5), never as an
//! update. The rule and its words are `k2_client::update_gate` (shared with
//! the desktop app and the CLI); daemon-latest.json names no product, so
//! the version is all this checks.

use crate::cli_response::CliResponse;
use k2_core::update_gate;

/// `update/check`: when the manifest's `version` is newer, the line that
/// refuses it as another product's (logged), else None.
pub(super) fn other_product(version: &str, newer: bool) -> Option<String> {
    if !newer {
        return None;
    }
    update_gate::logged("daemon check", update_gate::check_update_version(version)).err()
}

/// `latestKnown.newer`: newer than `current` and this product's.
pub(super) fn newer_update(version: &str, current: &str) -> bool {
    compare_versions(version, current) == std::cmp::Ordering::Greater
        && update_gate::check_update_version(version).is_ok()
}

/// `update/start` and `update/apply` (through `rollback_guard`): another
/// product's version is refused for everyone, the owner too (409,
/// `other_product`, with the line).
pub(super) fn product_guard(target: &str) -> Result<(), CliResponse> {
    update_gate::logged("daemon update", update_gate::check_update_version(target)).map_err(|line| CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": "other_product", "message": line } }).to_string(),
    })
}

/// Compare two version strings. THE ONE CANONICAL RULE (mirrored by the
/// renderer's `compareVersions` in `server-capabilities.ts` — keep the two
/// in lockstep):
///
///   1. A leading `v`/`V` is dropped.
///   2. Build metadata (`+...`) is ignored entirely.
///   3. The release core (`major.minor.patch[.…]`) compares numerically,
///      longest-wins on a prefix tie (`1.2.0` < `1.2.0.1`). Non-numeric
///      core components compare as 0 so a malformed manifest can never
///      report a spurious upgrade.
///   4. A version WITH a prerelease suffix (`-rc1`) sorts BEFORE the same
///      release WITHOUT one — `0.40.0-rc1 < 0.40.0 < 0.40.1`. Between two
///      prereleases of the SAME release, the prerelease identifier compares
///      ASCII-lexically (`-rc1 < -rc2`); this is intentionally simpler than
///      full SemVer §11 dot-segment rules — we only ship `-rcN` today.
///
/// Returns `Ordering` of `a` vs `b`.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    // Split "<core>-<prerelease>" after dropping a leading 'v' and any
    // '+build' metadata. The first '-' separates core from prerelease.
    fn split(v: &str) -> (Vec<u64>, Option<String>) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let v = v.split('+').next().unwrap_or(""); // drop build metadata
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p.to_string())),
            None => (v, None),
        };
        let nums = core
            .split('.')
            .map(|c| c.parse::<u64>().unwrap_or(0))
            .collect();
        (nums, pre)
    }

    let (na, pa) = split(a);
    let (nb, pb) = split(b);

    // Release core first.
    let n = na.len().max(nb.len());
    for i in 0..n {
        let x = na.get(i).copied().unwrap_or(0);
        let y = nb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }

    // Equal release core → a prerelease sorts BEFORE the bare release.
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less, // a is a prerelease of b
        (None, Some(_)) => Ordering::Greater, // b is a prerelease of a
        (Some(x), Some(y)) => x.cmp(&y),   // both prereleases → lexical
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ceiling() -> bool {
        k2_core::brand::OTHER_PRODUCT_FROM.is_some()
    }

    #[test]
    fn a_k2_update_is_taken() {
        assert_eq!(other_product("0.46.21", true), None);
        assert!(newer_update("0.46.21", "0.46.20"));
        assert!(!newer_update("0.46.20", "0.46.20"));
        assert!(product_guard("0.46.21").is_ok());
    }

    #[test]
    fn another_product_s_version_is_refused() {
        if !ceiling() {
            return;
        }
        let line = other_product("0.47.0", true).expect("refused");
        assert!(line.contains("different product") && line.contains("Use Upgrade to"), "{line}");
        assert_eq!(other_product("0.47.0", false), None, "only a newer version is judged");
        assert!(!newer_update("0.47.0", "0.46.20"));
        let r = product_guard("0.47.0-rc1").expect_err("refused");
        assert_eq!(r.status, "409 Conflict");
        assert!(r.body.contains("other_product") && r.body.contains("different product"), "{}", r.body);
    }
}

//! A K2 install takes only K2 updates (0.46.20, the last K2 release).
//!
//! 0.47.0 is K5: a new app built from brand/k5, released from the same
//! repo and signed with K2's own update keys. A K2 install reaches it
//! through the handover (Upgrade to K5, Download K5), never as an
//! in-place update. So every K2 updater refuses an update whose version
//! is [`crate::brand::OTHER_PRODUCT_FROM`] or above (a prerelease of it
//! too), with [`other_product_line`] in its log and in what it shows:
//!
//! - the desktop app's updater (`src-tauri/src/commands/updater.rs`),
//!   which also refuses a downloaded app whose bundle id isn't this
//!   brand's ([`check_bundle_id`]);
//! - the Linux package update (`src-tauri/.../linux_pkg_update.rs`);
//! - the daemon's own update (`k2-daemon` `update_routes`);
//! - `k2 daemon install` and `k2 update` (the shell CLI and the k5 CLI,
//!   which say the same line).
//!
//! Every other brand has no ceiling ([`check_update_version`] passes
//! everything; K5 itself updates to 0.47.x), but the bundle id check holds
//! for every brand: an app update is always this brand's own app.

use crate::brand::{OTHER_PRODUCT_FROM, PRODUCT_NAME, SUCCESSOR_NAME};

/// What a refusal's log line starts with.
pub const LOG_TAG: &str = "[update-gate]";

/// The release core of `v` (`x.y.z`, a leading `v` dropped, anything from
/// the first `-` or `+` left out; a part may end in lowercase letters, as
/// `0.40.150a`). None when it isn't one.
fn core(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = v.split(['-', '+']).next()?;
    let mut parts = v.split('.');
    let mut num = |last: bool| -> Option<u64> {
        let p = parts.next()?;
        let digits = if last { p.trim_end_matches(|c: char| c.is_ascii_lowercase()) } else { p };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) || digits.len() > 9 {
            return None;
        }
        digits.parse().ok()
    };
    let (a, b, c) = (num(false)?, num(false)?, num(true)?);
    parts.next().is_none().then_some((a, b, c))
}

/// The line every updater shows and logs when it refuses `version`
/// because it belongs to the product that follows this one.
pub fn other_product_line(version: &str) -> String {
    let v = version.trim();
    format!(
        "{v} is a different product ({SUCCESSOR_NAME}), not a {PRODUCT_NAME} update: {PRODUCT_NAME} installs only {PRODUCT_NAME} updates. Use Upgrade to {SUCCESSOR_NAME} instead."
    )
}

/// `r`, after writing its refusal (if any) to the log as one
/// `[update-gate] <area>: <line>` line.
pub fn logged(area: &str, r: Result<(), String>) -> Result<(), String> {
    if let Err(e) = &r {
        crate::log_debug!("{LOG_TAG} {area}: {e}");
    }
    r
}

/// [`check_update_version`] with an explicit ceiling (None: no ceiling).
pub fn check_update_version_with(ceiling: Option<&str>, version: &str) -> Result<(), String> {
    let Some(ceiling) = ceiling else {
        return Ok(());
    };
    let Some(top) = core(ceiling) else {
        return Err(format!("internal: the update ceiling {ceiling:?} is not a version; refusing every update"));
    };
    match core(version) {
        None => Err(format!(
            "the update's version {:?} can't be read, so {PRODUCT_NAME} can't tell it is a {PRODUCT_NAME} update; refusing it",
            version.trim()
        )),
        Some(v) if v >= top => Err(other_product_line(version)),
        Some(_) => Ok(()),
    }
}

/// `Ok` when `version` may be installed as an update of this build: below
/// [`OTHER_PRODUCT_FROM`] (brand k2: below 0.47.0, prereleases of 0.47.0
/// included in the refusal; a version that can't be read is refused).
/// `Err` is the line to log and show. Every other brand: always `Ok`.
pub fn check_update_version(version: &str) -> Result<(), String> {
    check_update_version_with(OTHER_PRODUCT_FROM, version)
}

/// Whether `version` reads as a version at or above [`OTHER_PRODUCT_FROM`]
/// (false when it can't be read, or the brand has no ceiling). What the
/// CLI's `update --app` and `daemon install` judge a tag or manifest by,
/// as the shell CLI's `_k2_other_product` does (cli/src/update.sh).
pub fn is_other_product(version: &str) -> bool {
    match (OTHER_PRODUCT_FROM.and_then(core), core(version)) {
        (Some(top), Some(v)) => v >= top,
        _ => false,
    }
}

/// [`check_bundle_id`] with the expected id given.
pub fn check_bundle_id_with(expected: &str, found: &str) -> Result<(), String> {
    if found == expected {
        return Ok(());
    }
    let tail = if OTHER_PRODUCT_FROM.is_some() {
        format!(" Use Upgrade to {SUCCESSOR_NAME} instead.")
    } else {
        String::new()
    };
    Err(format!(
        "the downloaded app is {found:?}, not {PRODUCT_NAME} ({expected}): this update is for a different product, and {PRODUCT_NAME} installs only {PRODUCT_NAME} updates.{tail}"
    ))
}

/// `Ok` when a downloaded app's bundle id is this brand's
/// (`[package] bundle_id`, `ids::APP`); `Err` is the line to log and show.
pub fn check_bundle_id(found: &str) -> Result<(), String> {
    check_bundle_id_with(crate::brand::ids::APP, found)
}

/// `CFBundleIdentifier` from an XML `Info.plist` (what Tauri writes into
/// every app it bundles): the `<string>` right after its `<key>`. None
/// when the key is missing, appears twice, or isn't followed by a string
/// (a binary plist included): the caller refuses then.
pub fn bundle_id_from_info_plist(text: &str) -> Option<String> {
    const KEY: &str = "<key>CFBundleIdentifier</key>";
    let mut found = text.match_indices(KEY);
    let (at, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let rest = text[at + KEY.len()..].trim_start();
    let rest = rest.strip_prefix("<string>")?;
    let end = rest.find("</string>")?;
    let id = rest[..end].trim();
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: Option<&str> = Some("0.47.0");

    #[test]
    fn a_k2_update_below_the_line_passes() {
        for v in ["0.46.20", "0.46.21", "v0.46.19", "0.40.150a", "0.46.99", " 0.46.20 "] {
            assert_eq!(check_update_version_with(TOP, v), Ok(()), "{v}");
        }
    }

    #[test]
    fn version_0_47_0_and_above_is_refused_as_another_product() {
        for v in ["0.47.0", "v0.47.0", "0.47.0-rc1", "0.47.1", "0.48.0", "1.0.0", "0.47.0+build"] {
            let e = check_update_version_with(TOP, v).expect_err(v);
            assert!(e.contains("is a different product") && e.contains("Use Upgrade to"), "{v}: {e}");
        }
    }

    #[test]
    fn an_unreadable_version_is_refused() {
        for v in ["", "junk", "0.47", "0.x.1", "0.46.1.2", "0.4a.1"] {
            let e = check_update_version_with(TOP, v).expect_err(v);
            assert!(e.contains("can't be read"), "{v}: {e}");
        }
    }

    #[test]
    fn no_ceiling_passes_everything() {
        for v in ["0.47.0", "1.0.0", "junk"] {
            assert_eq!(check_update_version_with(None, v), Ok(()), "{v}");
        }
    }

    /// This build's own ceiling: brand k2's is 0.47.0, every other brand's
    /// none.
    #[test]
    fn this_brand_s_ceiling() {
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(OTHER_PRODUCT_FROM, Some("0.47.0"));
            assert!(check_update_version("0.47.0").is_err());
            assert!(check_update_version("0.46.20").is_ok());
            assert_eq!(
                other_product_line("0.47.0"),
                "0.47.0 is a different product (K5), not a K2 update: K2 installs only K2 updates. Use Upgrade to K5 instead."
            );
            for v in ["0.47.0", "v0.47.0", "0.47.0-rc1", "0.47.0abc", "1.0.0"] {
                assert!(is_other_product(v), "{v}");
            }
            for v in ["0.46.20", "v0.46.99", "unknown", "", "0.47.0.1", "0.47"] {
                assert!(!is_other_product(v), "{v}");
            }
        } else {
            assert_eq!(OTHER_PRODUCT_FROM, None);
            assert!(check_update_version("0.47.0").is_ok());
            assert!(!is_other_product("0.47.0"));
        }
    }

    #[test]
    fn the_bundle_id_must_be_this_brand_s() {
        assert_eq!(check_bundle_id_with("dev.k2.app", "dev.k2.app"), Ok(()));
        let e = check_bundle_id_with("dev.k2.app", "dev.k5.app").expect_err("another product");
        assert!(e.contains("\"dev.k5.app\"") && e.contains("different product"), "{e}");
        assert!(check_bundle_id(crate::brand::ids::APP).is_ok());
        assert!(check_bundle_id("dev.k5.app.other").is_err());
    }

    const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>k2</string>
  <key>CFBundleIdentifier</key>
  <string>dev.k2.app</string>
  <key>CFBundleName</key><string>K2</string>
</dict></plist>"#;

    #[test]
    fn the_plist_s_bundle_id_is_read() {
        assert_eq!(bundle_id_from_info_plist(PLIST).as_deref(), Some("dev.k2.app"));
        assert_eq!(bundle_id_from_info_plist(&PLIST.replace("dev.k2.app", "dev.k5.app")).as_deref(), Some("dev.k5.app"));
        assert_eq!(bundle_id_from_info_plist("bplist00\u{1}"), None, "a binary plist");
        assert_eq!(bundle_id_from_info_plist(&PLIST.replace("CFBundleIdentifier", "X")), None, "no key");
        let twice = PLIST.replace("<key>CFBundleName</key>", "<key>CFBundleIdentifier</key><string>dev.k5.app</string><key>CFBundleName</key>");
        assert_eq!(bundle_id_from_info_plist(&twice), None, "the key twice");
        assert_eq!(bundle_id_from_info_plist(&PLIST.replace("dev.k2.app", "dev k2")), None, "not an id");
    }
}

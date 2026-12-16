//! Which `cli/text/study` files a build embeds. `build.rs` reads this file
//! too (`#[path]`), so the build and its tests use one rule.
//!
//! The updates page's part only our products have (`_updates-ours`: K5's
//! feed on dl.k5.dev, test releases on GitHub, the move from K2 to K5) is
//! printed only in a build that serves or receives the switch to K5
//! (brand k2 or k5, `crate::pages::OURS_SHOWN`).

/// The parts only brand k2 and k5 print; their product names stay as
/// written there (`build.rs`, `KEEPS_PRODUCT_NAMES`).
pub const OURS_ONLY: &[&str] = &["_updates-ours"];

/// Whether a build embeds the study file `key`. `bridge`: the build
/// serves or receives the switch to K5.
pub fn embeds(key: &str, bridge: bool) -> bool {
    bridge || !OURS_ONLY.contains(&key)
}

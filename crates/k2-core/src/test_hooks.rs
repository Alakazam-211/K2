//! Switches only test builds can turn on. Outside `cfg(test)` and the
//! `test-util` feature (enabled only through `[dev-dependencies]`, never by
//! a shipped binary's dependencies) each one is a constant `false`: a
//! shipped daemon never reads the environment for them.

/// `K2_TEST_GATEWAY_SIGNALS=off`: the daemon sends no signal to a verified
/// `--skin` helper, so a stop that fails can be tested
/// (`k2_daemon::publish_runtime::gateways`).
#[cfg(any(test, feature = "test-util"))]
pub fn gateway_signals_off() -> bool {
    std::env::var("K2_TEST_GATEWAY_SIGNALS").is_ok_and(|v| v == "off")
}

/// A shipped build: never.
#[cfg(not(any(test, feature = "test-util")))]
pub const fn gateway_signals_off() -> bool {
    false
}

//! kessel-pty's restart proof (`kessel_pty::proof`) against K5's own
//! host: the `k2-ptyd` binary under [`k2_ptyd::NAMES`] (`K2_HOME`, the
//! `k2p-` socket prefix, `K2_PTYD_*`). The same scenarios as kessel-pty's
//! `tests/restart.rs`, so K5 runs exactly the behaviour an outside user of
//! kessel-pty gets. With `RESTART_PTYD_BIN` / `RESTART_UPGRADE_TO` it mixes
//! builds (an older release's host, upgraded in place to this one).
//!
//! No libtest harness (`harness = false`): the proof re-runs this
//! executable as its controllers and the counter. `proof::test_main`
//! answers `--list` for cargo-nextest.

#[cfg(unix)]
fn main() {
    kessel_pty::proof::test_main(k2_ptyd::NAMES, env!("CARGO_BIN_EXE_k2-ptyd"), "restart_k5_proof");
}

#[cfg(not(unix))]
fn main() {}

//! The restart proof (`kessel_pty::proof`, see `examples/restart.rs`)
//! against `kessel-ptyd`: a counter on a PTY keeps running when the
//! controller that started it is killed, and a new controller process finds
//! the same child (same nonce and PID) and resumes at the old one's offset,
//! byte for byte; a ring overrun is reported as an exact gap; an in-place
//! upgrade keeps the child; a killed host or an expired orphan timeout is
//! reported as a lost session, never papered over by starting a new one.
//!
//! No libtest harness (`harness = false` in Cargo.toml): the proof re-runs
//! this executable as its controllers and the counter, and each must print
//! nothing but its own lines. `proof::test_main` answers `--list` for
//! cargo-nextest.

#[cfg(unix)]
fn main() {
    kessel_pty::proof::test_main(kessel_pty::Names::KESSEL, env!("CARGO_BIN_EXE_kessel-ptyd"), "restart_proof");
}

#[cfg(not(unix))]
fn main() {}

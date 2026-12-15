//! The restart proof (`examples/restart.rs`) as a test: a counter on a PTY
//! keeps running when the controller that started it is killed, and a new
//! controller process finds the same child (same nonce and PID) and resumes
//! at the old one's offset, byte for byte; a ring overrun is reported as an
//! exact gap; a killed host or an expired orphan timeout is reported as a
//! lost session, never papered over by starting a new one.
//!
//! No libtest harness (`harness = false` in Cargo.toml): the demo re-runs
//! this executable as controller A, controller B and the counter, and each
//! of those must print nothing but its own lines.

#[cfg(unix)]
#[path = "../examples/restart.rs"]
#[allow(dead_code)]
mod demo;

#[cfg(unix)]
fn main() {
    use demo::proof::{self, Options, Scenario};

    proof::role_main_if_requested();
    // The orphan scenario uses ptyd's millisecond orphan timeout, a test
    // knob that only debug builds honour.
    if !cfg!(debug_assertions) {
        panic!("the restart test needs a debug build of k2-ptyd");
    }
    let opts = Options { ptyd: env!("CARGO_BIN_EXE_k2-ptyd").into(), orphan_ms: 1500 };
    let all = [Scenario::Restart, Scenario::Gap, Scenario::HostLost, Scenario::OrphanExpired];
    let mut failed = Vec::new();
    for sc in all {
        match proof::run(&opts, sc).and_then(|r| proof::check(&r).map(|()| r)) {
            Ok(r) => {
                proof::print(&r);
                println!("test restart::{} ... ok", sc.name());
            }
            Err(e) => {
                eprintln!("test restart::{} ... FAILED: {e}", sc.name());
                failed.push(sc.name());
            }
        }
    }
    assert!(failed.is_empty(), "restart scenarios failed: {failed:?}");
    println!("test result: ok. {} passed", all.len());
}

#[cfg(not(unix))]
fn main() {}

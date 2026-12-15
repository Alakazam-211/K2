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
    use std::path::PathBuf;

    let names = kessel_pty::Names::KESSEL;
    proof::role_main_if_requested(&names);
    // The orphan scenario uses the host's millisecond orphan timeout, a
    // test knob that only debug builds honour.
    if !cfg!(debug_assertions) {
        panic!("the restart test needs a debug build of kessel-ptyd");
    }
    // `RESTART_PTYD_BIN` / `RESTART_UPGRADE_TO`: run against another
    // build of the host (an older release, say), and upgrade it in place to
    // another build. Default: this build, upgraded to itself.
    let ptyd: PathBuf = std::env::var_os("RESTART_PTYD_BIN").map(Into::into).unwrap_or_else(|| env!("CARGO_BIN_EXE_kessel-ptyd").into());
    let upgrade_to: Option<PathBuf> = std::env::var_os("RESTART_UPGRADE_TO").map(Into::into);
    match &upgrade_to {
        Some(u) => println!("host {}, upgraded to {}", ptyd.display(), u.display()),
        None => println!("host {}, upgraded to itself", ptyd.display()),
    }
    let opts = Options { ptyd, names, upgrade_to, orphan_ms: 1500 };
    let all = Scenario::ALL;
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

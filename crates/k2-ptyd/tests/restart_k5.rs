//! kessel-pty's restart proof (`crates/kessel-pty/examples/restart.rs`)
//! against K5's own host: the `k2-ptyd` binary under [`k2_ptyd::NAMES`]
//! (`K2_HOME`, the `k2p-` socket prefix, `K2_PTYD_*`). The same scenarios
//! as kessel-pty's `tests/restart.rs`, so K5 runs exactly the behaviour an
//! outside user of kessel-pty gets.
//!
//! No libtest harness (`harness = false`): the demo re-runs this
//! executable as its controllers and the counter.

#[cfg(unix)]
#[path = "../../kessel-pty/examples/restart.rs"]
#[allow(dead_code)]
mod demo;

#[cfg(unix)]
fn main() {
    use demo::proof::{self, Options, Scenario};
    use std::path::PathBuf;

    proof::role_main_if_requested(&k2_ptyd::NAMES);
    // The orphan scenario uses the host's millisecond orphan timeout, a
    // test knob that only debug builds honour.
    if !cfg!(debug_assertions) {
        panic!("the restart test needs a debug build of k2-ptyd");
    }
    // `RESTART_PTYD_BIN` / `RESTART_UPGRADE_TO`: run against another
    // build of the host (an older release, say), and upgrade it in place to
    // another build. Default: this build, upgraded to itself.
    let ptyd: PathBuf = std::env::var_os("RESTART_PTYD_BIN").map(Into::into).unwrap_or_else(|| env!("CARGO_BIN_EXE_k2-ptyd").into());
    let upgrade_to: Option<PathBuf> = std::env::var_os("RESTART_UPGRADE_TO").map(Into::into);
    match &upgrade_to {
        Some(u) => println!("host {}, upgraded to {}", ptyd.display(), u.display()),
        None => println!("host {}, upgraded to itself", ptyd.display()),
    }
    let opts = Options { ptyd, names: k2_ptyd::NAMES, upgrade_to, orphan_ms: 1500 };
    let all = Scenario::ALL;
    let mut failed = Vec::new();
    for sc in all {
        match proof::run(&opts, sc).and_then(|r| proof::check(&r).map(|()| r)) {
            Ok(r) => {
                proof::print(&r);
                println!("test restart_k5::{} ... ok", sc.name());
            }
            Err(e) => {
                eprintln!("test restart_k5::{} ... FAILED: {e}", sc.name());
                failed.push(sc.name());
            }
        }
    }
    assert!(failed.is_empty(), "restart scenarios failed: {failed:?}");
    println!("test result: ok. {} passed", all.len());
}

#[cfg(not(unix))]
fn main() {}

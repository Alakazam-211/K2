//! K5 Handover.app's executable (`dev.k5.app.handover`, handover PRD 6.4).
//!
//! Started by K5's app (the takeover engine), it takes `start`,
//! `write-vault` and `abort` on stdin and answers one JSON line each on
//! stdout (`k2_client::k5_bridge::receive::control`). It reads no
//! argument and no environment variable. Signed `--options
//! runtime,kill,hard,library` with no entitlements; K2 0.46.20 checks all
//! of that before it serves anything.
//!
//! Only a brand-k5 macOS build does anything; any other build prints one
//! refusal line and exits 2.

fn main() {
    k2_brand::mark::keep();
    // `--version` is the release scripts' exec check (AMFI): it runs
    // nothing else.
    if std::env::args_os().nth(1).is_some_and(|a| a == "--version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    std::process::exit(run());
}

#[cfg(all(k2_bridge_receive, target_os = "macos"))]
fn run() -> i32 {
    if std::env::args_os().len() > 1 {
        println!("{{\"ok\":false,\"verb\":\"\",\"reason\":\"bad-request\",\"detail\":\"this helper takes no arguments\"}}");
        return 2;
    }
    k2_client::k5_bridge::receive::control::helper_main()
}

#[cfg(not(all(k2_bridge_receive, target_os = "macos")))]
fn run() -> i32 {
    println!("{{\"ok\":false,\"verb\":\"\",\"reason\":\"not-in-this-build\",\"detail\":\"only K5 on a Mac receives\"}}");
    2
}

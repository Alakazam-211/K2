// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The switch to K5 (K2 0.46.20): `--retire-k2-app-items`, run headless
    // by K5 after its commit, before anything else starts. (A pending
    // switch makes it refuse; the window's own first check is in `run`.)
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    if let Some(code) = k2_lib::k5_bridge_headless(&args) {
        std::process::exit(code);
    }

    // The release's check of a built app (0.47.1): the parts the switch to
    // K5 finds, printed, then exit. Before anything starts, as --version.
    if let Some((out, code)) = k2_lib::switch_parts_flag(&args) {
        println!("{out}");
        std::process::exit(code);
    }

    // `k2 --version`: print and exit before anything starts. dev-build.sh /
    // release.sh exec an uninstalled bundle this way (AMFI check); a full
    // app start from there kickstarted the user's running daemon.
    if let Some(version) = k2_lib::version_flag_output(std::env::args()) {
        println!("{version}");
        return;
    }

    // 0.37.9 — raise RLIMIT_NOFILE so the Tauri process can hold
    // enough fds for many concurrent PTYs / WS sockets / watchers.
    // launchd-launched apps inherit a 256/1024 soft limit by default,
    // which saturates quickly when users open 10+ terminal panes.
    // No-op if already at the hard limit. Must run before anything
    // else opens fds.
    #[cfg(unix)]
    k2_client::process::raise_nofile_limit();

    // Fire the reqwest pool warmup IMMEDIATELY — before Tauri even
    // starts parsing the window config. reqwest::blocking's tokio
    // runtime takes ~500-800ms to materialize on first send(). By
    // spawning this thread at the very top of main(), it has a
    // head start on daemon startup + window hydration. Restored
    // terminals that spawn during React rehydration then hit an
    // already-warm pool instead of paying 600ms of first-call cost.
    k2_lib::warm_http_pool_async();

    k2_lib::run()
}

//! K2 daemon entry point.
//!
//! Launched by launchd (`~/Library/LaunchAgents/dev.k2.daemon.plist`,
//! `KeepAlive: true`), this process owns the persistent-agent runtime —
//! SQLite, the heartbeat scheduler, the agent_hooks HTTP server — so that
//! agents keep running while the Tauri app is quit and the laptop lid is
//! closed.
//!
//! On Windows release builds: `windows_subsystem = "windows"` so auto-start
//! from the thin client does not open a bare console window on the desktop
//! (k2-daemon is a CUI binary by default; the GUI app is already WINDOWS).

// Hide the console window for release Windows builds. Debug/dev builds keep
// a console so `cargo run -p k2-daemon` still shows logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//!
//! # Tokio runtime
//!
//! The binary is async-first: a multi-thread `#[tokio::main]` runtime hosts
//! the HTTP accept loop and (as more modules migrate in) the scheduler
//! ticks and the daemon→Tauri event channel. Each inbound
//! connection is handled by its own `tokio::spawn` task so a slow or
//! long-lived connection (future WS upgrades, streaming responses) never
//! stalls the accept loop.
//!
//! # Scaffolding pass (0.33.0-dev)
//!
//! Binds a loopback TCP listener on a random port and publishes the
//! port + freshly-generated auth token through four filesystem
//! channels:
//!
//! - `~/.k2/daemon.port` / `~/.k2/daemon.token` — daemon-specific
//!   addresses used by Tauri's `DaemonClient` and by
//!   `k2 daemon status` to reach the daemon's control-plane
//!   endpoints regardless of who owns the CLI-facing HTTP surface.
//! - `~/.k2/heartbeat.port` / `~/.k2/heartbeat.token` — **the**
//!   CLI-facing surface since Phase 4 H7. Pre-Phase-4 this file was
//!   owned by Tauri's agent_hooks HTTP server; H7 retires that
//!   listener and makes the daemon the sole writer. The CLI
//!   (`cli/k2`) + every filesystem hook script reads these files
//!   to discover the server on every request, so a daemon restart
//!   (which rotates the random port) propagates instantly without
//!   any running consumer needing to be restarted itself.

// The whole daemon lives in the library (one module graph, one copy of
// every static, each unit test compiled and run once). See
// `k2_daemon::daemon_main`.
// The marker the release signer needs exactly once in a Linux daemon asset
// (scripts/sign-daemon.sh → scripts/lib/check-daemon-asset.py): it ties the
// bytes to the release version before mac-b signs them.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[used]
static BUILD_MARKER: &str = concat!("K2_DAEMON_BUILD v=", env!("CARGO_PKG_VERSION"), " os=linux arch=x86_64;");
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[used]
static BUILD_MARKER: &str = concat!("K2_DAEMON_BUILD v=", env!("CARGO_PKG_VERSION"), " os=linux arch=aarch64;");
// The standalone macOS daemon too (prd-signing-user-v1 S3): the signing user
// checks the release version in the bytes it is asked to sign.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[used]
static BUILD_MARKER: &str = concat!("K2_DAEMON_BUILD v=", env!("CARGO_PKG_VERSION"), " os=macos arch=aarch64;");
// The Intel Mac's standalone daemon (0.47.0, k2-daemon-macos-x86_64): the
// same check, its own arch.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
#[used]
static BUILD_MARKER: &str = concat!("K2_DAEMON_BUILD v=", env!("CARGO_PKG_VERSION"), " os=macos arch=x86_64;");
// The Windows daemon too: the signing user checks it before Authenticode-signing.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[used]
static BUILD_MARKER: &str = concat!("K2_DAEMON_BUILD v=", env!("CARGO_PKG_VERSION"), " os=windows arch=x86_64;");

fn main() {
    // Referenced so no linker drops it.
    #[cfg(any(
        all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")),
        all(target_os = "macos", any(target_arch = "x86_64", target_arch = "aarch64")),
        all(target_os = "windows", target_arch = "x86_64")
    ))]
    std::hint::black_box(BUILD_MARKER);
    // A test build carries K2's test-build flag (k2-core `test-util`, which
    // only dev-dependencies turn on); the release byte checks refuse it.
    // Referenced here so the linker keeps it in the binary.
    std::hint::black_box(k2_core::test_build_flag());
    k2_daemon::daemon_main::run();
}

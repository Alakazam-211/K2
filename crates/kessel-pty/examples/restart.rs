//! Restart proof: a program on a PTY outlives the controller that started
//! it. Controller A spawns a counter and is killed; controller B, a new
//! process, finds the same child and resumes at A's offset, byte for byte.
//! The scenarios and what each must show are in `kessel_pty::proof`
//! (`src/proof.rs`).
//!
//! ```text
//! cargo build -p kessel-pty --bins
//! cargo run -p kessel-pty --example restart                    # finds target/<profile>/kessel-ptyd
//! cargo run -p kessel-pty --example restart -- /path/to/kessel-ptyd gap
//! ```
//!
//! Scenarios: `restart`, `gap`, `upgrade`, `host-lost` (all four by
//! default). Everything lives under a fresh private temp directory, removed
//! at the end.

#[cfg(unix)]
fn main() {
    let names = kessel_pty::Names::KESSEL;
    // The demo re-runs this executable as controller A, controller B and
    // the counter.
    kessel_pty::proof::role_main_if_requested(&names);
    std::process::exit(kessel_pty::proof::example_main(names));
}

#[cfg(not(unix))]
fn main() {
    eprintln!("the host runs on macOS and Linux only");
}

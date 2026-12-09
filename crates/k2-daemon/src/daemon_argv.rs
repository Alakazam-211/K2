//! What the daemon's command line may be (0.47.0, the Steward's ruling).
//!
//! An argument the daemon doesn't know used to be ignored, and the daemon
//! booted for real. That is how a K5 daemon given K2's
//! `--k5-person-check restore` (a mode only brand k2's daemon has) took over
//! a person's `~/.k2` instead of asking them anything. Now the first thing
//! [`crate::daemon_main::run`] does, before any home is read, the move lock
//! or the first check, is [`check`]: a command line that isn't one of this
//! build's [`modes`] (or no arguments at all, the daemon itself) gets a usage
//! line on stderr and exit [`EXIT_USAGE`].
//!
//! [`modes`] is the one list, per build (brand and system): a test reads the
//! dispatch in `run` and the K2 handover's first check and fails when a mode
//! there is missing from it.

use std::ffi::OsString;

/// The exit for a command line the daemon doesn't take.
pub const EXIT_USAGE: i32 = 2;

/// Where a mode's word must stand on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// The first argument; what follows is the mode's own to read (and
    /// refuse): `--vault-run … -- <program>`, `--k5-person-check <id>`.
    First,
    /// Any argument: `--version`, `--help`, `--skin-gateway` (its parser
    /// refuses a flag it doesn't know).
    Anywhere,
    /// The whole command line: `--keep-alive` (Windows).
    Only,
}

/// A mode the daemon answers instead of booting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub arg: &'static str,
    pub at: At,
    /// Who starts it (for `--help`).
    pub what: &'static str,
}

/// This build's modes. Brand k2 has the handover's modes (its app and K5's
/// engine run K2's own daemon with them); brand k5 on macOS and Linux has
/// the takeover's undo (K5's engine runs K5's daemon with it). No brand's
/// app, installer, unit or CLI starts the daemon with another brand's mode.
pub fn modes() -> Vec<Mode> {
    #[allow(unused_mut)]
    let mut m = vec![
        Mode { arg: "--version", at: At::Anywhere, what: "print the version" },
        Mode { arg: "-V", at: At::Anywhere, what: "print the version" },
        Mode { arg: "--help", at: At::Anywhere, what: "print this help" },
        Mode { arg: "-h", at: At::Anywhere, what: "print this help" },
        Mode { arg: crate::vault::run::ARG, at: At::First, what: "the CLI's vault run helper" },
        Mode { arg: k2_core::agent_fence::ARG, at: At::First, what: "an isolated agent terminal's exec helper" },
        Mode { arg: "--skin-gateway", at: At::Anywhere, what: "a published App's browser helper (the daemon starts it)" },
    ];
    #[cfg(windows)]
    m.push(Mode { arg: crate::keep_alive::ARG, at: At::Only, what: "the logon Run value's supervisor" });
    #[cfg(k2_bridge_serve)]
    m.extend([
        Mode {
            arg: k2_core::k5_bridge::person::PERSON_CHECK_ARG,
            at: At::First,
            what: "the app's person check on Windows (Restore)",
        },
        Mode {
            arg: crate::k5_handover::move_back_mode::MOVE_BACK_ARG,
            at: At::First,
            what: "Move back to K2 (the app)",
        },
        Mode {
            arg: k2_core::k5_bridge::retire::VAULT_MODE_ARG,
            at: At::First,
            what: "retire K2's vault keys (the app, after the switch)",
        },
    ]);
    #[cfg(all(unix, k2_bridge_receive))]
    m.push(Mode { arg: crate::k5_takeover::UNDO_HOME_ARG, at: At::First, what: "K5's takeover undo of the home move" });
    #[cfg(all(target_os = "macos", k2_bridge_receive))]
    m.push(Mode { arg: crate::k5_takeover::VAULT_SWEEP_ARG, at: At::Only, what: "K5's takeover undo: delete K5's vault items" });
    m
}

/// macOS hands an app it starts from Finder a `-psn_…` (process serial
/// number) argument. Alone, it is the daemon itself.
fn launch_services_noise(a: &str) -> bool {
    cfg!(target_os = "macos") && a.starts_with("-psn_")
}

/// `Ok` when the command line is the daemon or one of [`modes`]; else the
/// usage line. `raw_args[0]` is the program.
pub fn check(raw_args: &[OsString]) -> Result<(), String> {
    let args = raw_args.get(1..).unwrap_or(&[]);
    let Some(first) = args.first() else { return Ok(()) };
    let modes = modes();
    // A first-word mode owns the rest of the line (a vault-run child's
    // arguments may be anything, even not UTF-8).
    if let Some(f) = first.to_str() {
        if modes.iter().any(|m| m.at == At::First && m.arg == f) {
            return Ok(());
        }
        if args.len() == 1 && (modes.iter().any(|m| m.at == At::Only && m.arg == f) || launch_services_noise(f)) {
            return Ok(());
        }
    }
    if args.iter().any(|a| a.to_str().is_some_and(|a| modes.iter().any(|m| m.at == At::Anywhere && m.arg == a))) {
        return Ok(());
    }
    let shown = first.to_string_lossy();
    Err(format!(
        "k2-daemon: unknown argument {shown:?}; nothing was started and no home was read (k2-daemon --help lists what this build takes)"
    ))
}

/// Modes taken but never listed: internal steps of another program (the
/// takeover undo's vault sweep, run only by K5's app).
pub const HIDDEN: &[&str] = &["--k5-vault-sweep"];

/// The modes, for `--help`: one line each, the internal ones marked.
pub fn help_lines() -> String {
    let mut out = String::new();
    for m in modes() {
        if matches!(m.arg, "--version" | "-V" | "--help" | "-h") || HIDDEN.contains(&m.arg) {
            continue;
        }
        out.push_str(&format!("  k2-daemon {:<24} {}\n", m.arg, m.what));
    }
    out
}

#[cfg(test)]
#[path = "daemon_argv_tests.rs"]
mod tests;

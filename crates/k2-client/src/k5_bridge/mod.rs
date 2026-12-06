//! The handover from K2 to K5 (`handover v1`).
//!
//! K2 0.46.20 is the last K2, so its side is small and fixed:
//! - the person confirms at this computer before anything is read (arm);
//! - K2's daemon serves what the app holds, once, to a K5 helper whose code
//!   signature it checked, over a socket in the home (serve);
//! - while a switch is pending, K2's daemon, app and command line start
//!   nothing ([`pending`]);
//! - two headless modes remove K2's old copies after K5 has committed
//!   ([`retire`]);
//! - when a switch was left half done, K2 offers a way back only when the
//!   facts say nothing of K5's holds a key ([`restore`]).
//!
//! Everything that can grow lives in K5. This module holds the K2 side and
//! the wire types both sides share. Platform calls (the keychain, code
//! signatures, the person check) sit behind traits so the rules run in
//! tests on any system; the macOS versions are in [`mac`].
//!
//! Built only for brand `k2` (the serve side) and brand `k5` (the shared
//! types, the handoff file's writer and the takeover socket); a partner
//! build has none of it (`k2_brand::bridge`).

pub mod frame;
pub mod keychain;
pub mod peer;
pub mod real_home;
pub mod records;
pub mod secret_buf;
pub mod version;

// K2 reads it (serve); K5's engine writes it (receive, Mac and Linux).
#[cfg(any(k2_bridge_serve, unix))]
pub mod handoff;
#[cfg(k2_bridge_serve)]
pub mod move_back;
#[cfg(k2_bridge_serve)]
pub mod moved;
// The flag's format and its fail-closed reader: K2's first check (serve)
// and K5's engine, which writes it and re-reads it (receive).
pub mod pending;
// The person's step (every brand: K2's Restore and Move back, K5's Linux
// confirm of the switch, and the Windows Hello-or-password rule the
// daemon's own Windows presence check follows in any brand).
pub mod person;
#[cfg(k2_bridge_serve)]
pub mod restore;
#[cfg(k2_bridge_serve)]
pub mod retire;
#[cfg(all(k2_bridge_serve, any(target_os = "macos", all(test, unix))))]
pub mod run_dir;
#[cfg(all(k2_bridge_serve, any(target_os = "macos", all(test, unix))))]
pub mod serve;

#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod lock_handoff;
/// Which home a K5 build uses beside an idle K2 home (F4: never moved
/// without K2's switch). Brand k5 only (and tests).
#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod home_choice;
/// Whether this computer is a server (no desktop app to ask): there K5
/// keeps K2's home in place (`home_choice::Kept`). Brand k5 only (and tests).
#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod server_home;
/// The "Finish the switch in K2" wait: what K5 watches in K2's home
/// (read-only) to leave the wait. Brand k5 only (and tests).
#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod switch_wait;
/// K5's handover helper (`K5 Handover.app`): receives what K2 serves and
/// writes it as K5's items. Brand k5 only (tests build it everywhere, to
/// run it against K2's own serve code).
#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod receive;
/// K5's import record and the one list of failure reasons K5 shows.
#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod import_record;
/// K2's server labels from its own WebKit storage (display only).
#[cfg(all(unix, any(all(k2_bridge_receive, feature = "k2-labels"), test)))]
pub mod k2_labels;
/// After K5's commit: the vault's new key, then K2's old copies removed
/// (PRD 6.9 steps 12-14; 7.2-7.4). Brand k5 only (and tests).
#[cfg(all(unix, any(k2_bridge_receive, test)))]
pub mod after_commit;

#[cfg(target_os = "macos")]
pub mod mac;

#[cfg(k2_bridge_serve)]
pub mod win_acl;

/// The handover protocol's version (the frame header's `v`).
pub const PROTOCOL_V: u64 = 1;

/// The exit code of K2's daemon, app and command line when they start
/// nothing (the same 77 as the marker's: "stopped for good, do not
/// restart").
pub const EXIT_STOPPED_FOR_K5: i32 = crate::takeover_marker::EXIT_K5_OWNS_HOME;

/// The socket K2's daemon listens on while armed, under the real home's
/// K2 folder: `<home>/.k2/run/k5-handover.sock`.
pub const RUN_DIR: &str = "run";
pub const SOCKET_NAME: &str = "k5-handover.sock";
/// How long an arm lasts.
pub const ARM_SECONDS: u64 = 15 * 60;

/// K2's serve record, in the K2 home's `app-state` (it moves with the home).
pub const SERVE_RECORD: &str = "k5-handover-served.json";
/// K5's import record, in the K5 home's `app-state` (K5 writes it).
pub const IMPORT_RECORD: &str = "k2-handover.json";
/// The folder both records live in.
pub const APP_STATE_DIR: &str = "app-state";

/// The verb K2's app sends with its own items.
pub const VERB_APP_SET: &str = "app-set";
/// The verb K5's handover helper sends to receive the bundle.
pub const VERB_RECEIVE: &str = "receive";

/// The audit line for a refused peer or a failed person check, followed
/// by `:<reason>`.
pub const AUDIT_REFUSED: &str = "k5-handover-refused";

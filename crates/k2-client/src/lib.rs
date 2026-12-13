//! K2 client-side shared crate: what the thin client (`src-tauri`) needs
//! from the K2 code base without linking `k2-core`.
//!
//! Contents are leaf helpers with no database, no daemon state and no
//! heavy dependencies: K2 home paths, process bootstrap (login-shell PATH,
//! RLIMIT_NOFILE, SIGPIPE), the launchd daemon / menu-bar plists and the
//! bundle layout, the one-time home + launchd-label migrations, the macOS
//! keychain writer and the Connect account-session item, release SHA256SUMS,
//! Design-mode note clamps, editor discovery, perf timers, the air-gap env
//! switch, a read-only view of three `settings.json` fields, the registry
//! of setting names and which folder is a workspace's private one.
//!
//! `k2-core` depends on this crate and re-exports every module at its old
//! `k2_core::<module>` path, so daemon code is unchanged. Real logic (DB,
//! workspaces, heartbeats, agents) stays in k2-core and is reached by the
//! thin client over the daemon's `/cli/*` routes (daemon-first).

/// Safe `eprintln!` replacement that silently ignores stderr write
/// failures (a Finder-launched app has no tty; `eprintln!` would panic on
/// broken pipe). Same body as `k2_core::log_debug!`.
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr(),
            "{} {}",
            $crate::log_timestamp(),
            format_args!($($arg)*)
        );
    }};
}

/// RFC3339 UTC timestamp (millisecond precision, `Z`) for [`log_debug!`].
pub fn log_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The Connect account database: its allow-list and the check a base must
/// pass before a password or token is sent to it (connect-db-guard-v1).
pub mod account_db;
pub mod account_session;
pub mod airgap;
pub mod app_settings_view;
pub mod bg_proc;
/// The product's names, one definition each (`k2_core::brand`).
pub mod brand;
/// The brand's name macros, from the brand file (`k2-brand`), at this
/// crate's root as before (`k2_core::cli_name!`, `k2_core::product_name!`),
/// `login_name!` for the sign-in account's name, `helper_name!` for a
/// helper program's file name, `box_zone!` for the box zone, `site_host!` for the site.
pub use k2_brand::{box_zone, cli_name, helper_name, login_name, product_name, site_host};
pub mod browser_notes;
/// The retired `k2so` CLI alias check, on every OS (Windows Install CLI too).
pub mod cli_alias;
/// The Linux desktop app's copy of the `k2` script (never through a link).
#[cfg(unix)]
pub mod cli_copy;
/// `k2` on the person's PATH with no admin prompt (0.46.11). Builds on
/// every OS: the names, what the commands run ([`cli_install::Choice`])
/// and the binary check are shared; the links, the PATH heal and the swap
/// are Unix only (Windows keeps its Install CLI, `k2.cmd` in
/// `%LOCALAPPDATA%\K2\bin`).
pub mod cli_install;
/// The macOS power helper's `cli-link` verb (protocol 2, 0.47.5): its
/// contract and its root side, shared by the helper and the app.
pub mod cli_root_link;
/// Where an installed app's shell CLI is (`cli/k2` in every brand), and a
/// Linux package's programs (0.47.1).
pub mod bundled_script;
/// A systemd system unit of a given name: present, masked or unreadable,
/// and whose folder it is in (K5's switch and `daemon install`, 0.47.3).
pub mod system_units;
pub mod daemon_lifecycle;
pub mod download_file;
pub mod editors;
pub mod env_names;
pub mod events;
pub mod hosts;
pub mod login_path;
/// macOS process facts from libproc and sysctl (no setuid `ps`). Built
/// for tests everywhere so its reply parser is tested on Linux too.
#[cfg(any(target_os = "macos", test))]
pub mod mac_proc;
pub mod keychain_exact;
#[cfg(target_os = "macos")]
pub mod macos_keychain;
#[cfg(target_os = "macos")]
pub mod macos_keychain_exact;
/// K5's home move (debut row I3): `~/.k2` to `~/.k5` plus a link, dark
/// (the k5 brand only).
pub mod home_move;
pub mod migration_home;
pub mod migration_launchd;
pub mod path_env;
pub mod paths;
pub mod perf;
pub mod proc_ancestry;
pub mod proc_tree;
pub mod process;
pub mod proxy_rule;
pub mod release_sums;
pub mod update_gate;
/// K5's GitHub fallback when its own download host doesn't answer (brand
/// k5 only; every other brand: none).
pub mod update_fallback;
/// Stable or beta updates ("Get beta updates", brand k5 only).
pub mod update_channel;
pub mod wake;
#[cfg(windows)]
pub mod win_autostart;
/// Git Bash for the bash CLI on Windows: the `k2.cmd` wrapper and the
/// search the k5 command line shares with it. Builds everywhere so its
/// search is tested everywhere.
pub mod win_cli;
/// A workspace's private folder: `.k5`, `.k2`, or an older workspace's `.k2so`.
pub mod workspace_dir;
/// K5's takeover marker: its format, K5's writer and a careful reader
/// (brand k2 and k5 builds only).
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
pub mod takeover_marker;
/// The handover from K2 to K5 (the last K2, 0.46.20): the K2 side in a
/// brand-k2 build, the shared wire types in brand k2 and k5, nothing in a
/// partner build.
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
pub mod k5_bridge;
/// K5's takeover of a K2 install (lane L2's engine at the v2 steps):
/// brand k5 only (its tests also run in a brand-k2 test build).
#[cfg(all(unix, any(k2_bridge_receive, all(test, k2_bridge_serve))))]
pub mod takeover;

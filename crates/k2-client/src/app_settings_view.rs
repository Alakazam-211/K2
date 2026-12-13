//! Read-only view of the `~/.k2/settings.json` fields the thin client and
//! k2-client act on locally: `keepDaemonOnQuit` (red close button), `airgap`
//! (updater refusals), `boardFilePreview` (the Quit menu), `wakeScheduler`
//! (forwarded to the daemon's heartbeat install routes) and `k5CliBeta`
//! (what the `k2` and `k5` links run, `crate::cli_install`; the daemon and
//! the app read it here, so they never disagree) and `betaUpdates` (which
//! update feed the app's updater reads, `crate::update_channel`).
//!
//! The daemon owns `settings.json` (`k2_core::app_settings`); this view
//! never writes it. Field names, serde defaults and the "any parse problem
//! → defaults" rule match `k2_core::app_settings::load()` for these fields;
//! k2-core's `client_settings_view_matches_load` test pins that. One
//! difference: when the file is valid JSON but an UNRELATED field has the
//! wrong type, `load()` falls back to defaults for every field, while this
//! view still reads these three.

use serde::Deserialize;
use std::path::PathBuf;

/// `~/.k2/settings.json` (same resolution as `k2_core::app_settings`).
pub fn settings_file() -> PathBuf {
    crate::paths::k2_home()
        .join("settings.json")
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsView {
    #[serde(default = "default_true")]
    pub keep_daemon_on_quit: bool,
    #[serde(default)]
    pub airgap: bool,
    /// The dark Board tab (prd-board-tab-v1): the shell's Quit asks about a board file's unsaved edit only while on.
    #[serde(default)]
    pub board_file_preview: bool,
    #[serde(default)]
    pub wake_scheduler: WakeSchedulerView,
    /// New k5 command (Beta): the `k2` and `k5` links run the k5 binary when
    /// it is there and is this release's. Missing, it is
    /// [`K5_CLI_BETA_DEFAULT`]: off in brand k2, on in brand k5.
    #[serde(default = "k5_cli_beta_default")]
    pub k5_cli_beta: bool,
    /// "Get beta updates" (`betaUpdates`): None when no one has set it
    /// (the build's default then, [`crate::update_channel::beta_on`]). The
    /// app's updater reads it here, the daemon's in `k2_core::app_settings`.
    #[serde(default)]
    pub beta_updates: Option<bool>,
}

/// The new k5 command's default (`k5CliBeta` when the file doesn't say):
/// on in brand k5 from 0.47.0, the brand whose command is
/// `k5` and that still carries the shell CLI the owner can switch back to;
/// off in every other brand (brand k2 as before; a brand with no shell CLI
/// runs the k5 program by build, `cli_install::CLI_NO_BASH`).
pub const K5_CLI_BETA_DEFAULT: bool =
    crate::brand::same_text(crate::brand::BRAND_ID, k2_brand::bridge::RECEIVE_BRAND) && !crate::brand::CLI_NO_BASH;

fn k5_cli_beta_default() -> bool {
    K5_CLI_BETA_DEFAULT
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeSchedulerView {
    #[serde(default = "default_wake_mode")]
    pub mode: String,
    #[serde(default = "default_wake_interval")]
    pub interval_minutes: u32,
    #[serde(default)]
    pub wake_system: bool,
}

fn default_true() -> bool {
    true
}
fn default_wake_mode() -> String {
    "on_demand".to_string()
}
fn default_wake_interval() -> u32 {
    1
}

impl Default for WakeSchedulerView {
    fn default() -> Self {
        Self { mode: default_wake_mode(), interval_minutes: default_wake_interval(), wake_system: false }
    }
}

impl Default for AppSettingsView {
    fn default() -> Self {
        Self {
            keep_daemon_on_quit: true,
            airgap: false,
            board_file_preview: false,
            wake_scheduler: WakeSchedulerView::default(),
            k5_cli_beta: K5_CLI_BETA_DEFAULT,
            beta_updates: None,
        }
    }
}

/// Parse raw `settings.json` text. Invalid JSON, or a wrong type on one of
/// these fields, gives the defaults (as `load()` does).
pub fn parse(raw: &str) -> AppSettingsView {
    serde_json::from_str(raw).unwrap_or_default()
}

/// Read `~/.k2/settings.json`. Missing or unreadable → defaults.
pub fn load() -> AppSettingsView {
    match std::fs::read_to_string(settings_file()) {
        Ok(raw) => parse(&raw),
        Err(_) => AppSettingsView::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_empty_or_garbage() {
        assert_eq!(parse("{}"), AppSettingsView::default());
        assert_eq!(parse("not json"), AppSettingsView::default());
        let d = AppSettingsView::default();
        assert!(d.keep_daemon_on_quit);
        assert!(!d.airgap);
        assert_eq!(d.wake_scheduler.mode, "on_demand");
        assert_eq!(d.wake_scheduler.interval_minutes, 1);
        assert!(!d.wake_scheduler.wake_system);
        assert_eq!(d.k5_cli_beta, K5_CLI_BETA_DEFAULT, "the new k5 command's default is the brand's");
        assert_eq!(d.beta_updates, None, "no one set beta updates");
        assert_eq!(parse(r#"{"betaUpdates": true}"#).beta_updates, Some(true));
        assert_eq!(parse(r#"{"betaUpdates": false}"#).beta_updates, Some(false));
    }

    /// The new k5 command is on by default in brand k5 alone: off in brand
    /// k2 (as before 0.47.0), and in a brand with no shell CLI (the k5
    /// program is its command by build). A file that leaves the key out
    /// reads the default; one that says it reads what it says.
    #[test]
    fn the_k5_cli_default_is_brand_k5s_alone() {
        let k5 = crate::brand::BRAND_ID == "k5";
        // Through a binding: the default is a const (clippy's
        // assertions_on_constants).
        let on_by_default = K5_CLI_BETA_DEFAULT;
        assert_eq!(on_by_default, k5 && !crate::brand::CLI_NO_BASH, "brand {}", crate::brand::BRAND_ID);
        if crate::brand::BRAND_ID == "k2" {
            assert!(!on_by_default, "brand k2 keeps the script by default");
        }
        if k5 {
            assert!(on_by_default, "brand k5 runs the k5 program by default");
        }
        assert_eq!(parse(r#"{"airgap": false}"#).k5_cli_beta, K5_CLI_BETA_DEFAULT, "missing reads the default");
        assert!(parse(r#"{"k5CliBeta": true}"#).k5_cli_beta);
        assert!(!parse(r#"{"k5CliBeta": false}"#).k5_cli_beta, "a stored off is kept in every brand");
    }

    #[test]
    fn reads_the_k5_cli_beta_switch() {
        assert!(parse(r#"{"k5CliBeta": true}"#).k5_cli_beta);
        assert!(!parse(r#"{"k5CliBeta": false}"#).k5_cli_beta);
        assert_eq!(parse(r#"{"k5CliBeta": "yes"}"#), AppSettingsView::default(), "a wrong type gives the defaults");
    }

    #[test]
    fn reads_the_three_fields_and_ignores_the_rest() {
        let v = parse(
            r#"{"keepDaemonOnQuit": false, "airgap": true, "theme": "x",
                "wakeScheduler": {"mode": "heartbeat", "intervalMinutes": 15, "wakeSystem": true}}"#,
        );
        assert!(!v.keep_daemon_on_quit);
        assert!(v.airgap);
        assert_eq!(v.wake_scheduler, WakeSchedulerView { mode: "heartbeat".into(), interval_minutes: 15, wake_system: true });
    }

    #[test]
    fn a_wrong_type_on_a_viewed_field_gives_defaults() {
        assert_eq!(parse(r#"{"keepDaemonOnQuit": "no", "airgap": true}"#), AppSettingsView::default());
        assert_eq!(parse(r#"{"wakeScheduler": {"intervalMinutes": "5"}}"#), AppSettingsView::default());
    }
}

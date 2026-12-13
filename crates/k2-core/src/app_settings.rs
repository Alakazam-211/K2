//! Daemon-owned global application settings (`~/.k2/settings.json`).
//!
//! Phase 2 Unit 7a — moves the `AppSettings` schema + on-disk
//! tmp-and-rename writer from `src-tauri/src/commands/settings.rs` into
//! k2-core so the daemon can serve `/cli/settings/{get,update,reset}`
//! without Tauri being present.
//!
//! The daemon is the only writer: Tauri's `settings_update` proxies to
//! `POST /cli/settings/update`, and [`update`] holds [`SETTINGS_LOCK`]
//! across load+merge+save.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use crate::cli_name;


// ── Settings types (moved verbatim from src-tauri/src/commands/settings.rs) ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSettings {
    #[serde(default = "default_font_family")]
    pub font_family: String,
    #[serde(default = "default_font_size")]
    pub font_size: u32,
    #[serde(default = "default_cursor_style")]
    pub cursor_style: String,
    #[serde(default = "default_scrollback")]
    pub scrollback: u32,
    #[serde(default = "default_true")]
    pub natural_text_editing: bool,
    /// k2-ptyd (PRD prd-k2-ptyd-v1 P67): `terminal.ptyd` = `off` | `on` |
    /// `auto` — host agent terminals in k2-ptyd so they survive daemon
    /// restarts and updates. `K2_PTYD` in the daemon's env wins. Empty =
    /// `auto` = on (0.46.5 default on macOS and Linux); `off` turns it off.
    /// Never written while unset, so an untouched settings.json stays
    /// byte-identical.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ptyd: String,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        default_terminal()
    }
}

fn default_font_family() -> String {
    "MesloLGM Nerd Font".to_string()
}
fn default_font_size() -> u32 {
    13
}
fn default_cursor_style() -> String {
    "bar".to_string()
}
fn default_scrollback() -> u32 {
    5000
}

fn default_agent() -> String {
    "claude".to_string()
}

/// K2 Mail (prd-email-server-v1 §8.4 / D4) — GLOBAL default agent-send
/// gating mode. **MUST stay "off"**: outbound email is opt-in, per
/// workspace, fail-closed.
/// MCS3: linked (Google / Microsoft) calendars are on until the owner
/// turns them off.
fn default_linked_calendars() -> bool {
    true
}

fn default_mail_agent_send() -> String {
    "off".to_string()
}

/// K2 Mail (prd-email-server-v1 §7.2 / D6) — GLOBAL default address
/// cap per agent. 0 = unlimited.
fn default_mail_address_cap() -> u32 {
    5
}

/// Live docs (Markdown multiplayer v1, K1): the box-wide memory budget for
/// loaded docs, in MiB. Idle docs unload, least recently used first, past it.
pub const DEFAULT_DOCS_MEMORY_BUDGET_MIB: u64 = 256;

fn default_docs_memory_budget_mib() -> u64 {
    DEFAULT_DOCS_MEMORY_BUDGET_MIB
}

/// Fallback mailbox disk quota for new mints when the workspace has no
/// override. **0 = unlimited.** Mail-manage sets a cap per inbox.
/// Existing addresses are not retrofitted.
fn default_mail_quota_bytes() -> u64 {
    0
}

/// Fallback mailbox message cap for new mints when the workspace has no
/// override. **0 = unlimited.**
fn default_mail_quota_messages() -> u64 {
    0
}

/// P1.C — default Active-Bar tenure window: 24 hours.
fn default_active_window_hours() -> u32 {
    24
}

fn default_session_archive_days() -> u32 {
    14
}

fn default_left_panel_tab() -> String {
    "files".to_string()
}
fn default_right_panel_tab() -> String {
    "history".to_string()
}
fn default_left_panel_tabs() -> Vec<String> {
    vec!["files".to_string(), "agents".to_string()]
}
fn default_right_panel_tabs() -> Vec<String> {
    vec![
        "history".to_string(),
        "changes".to_string(),
        "reviews".to_string(),
    ]
}

fn default_terminal() -> TerminalSettings {
    TerminalSettings {
        font_family: "MesloLGM Nerd Font".to_string(),
        font_size: 13,
        cursor_style: "bar".to_string(),
        scrollback: 5000,
        natural_text_editing: true,
        ptyd: String::new(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimerSettings {
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_true")]
    pub countdown_enabled: bool,
    #[serde(default = "default_countdown_theme")]
    pub countdown_theme: String,
    #[serde(default)]
    pub skip_memo: bool,
    #[serde(default)]
    pub timezone: String,
    #[serde(default)]
    pub custom_themes: Vec<serde_json::Value>,
}

/// PRD connect-login-edge-only S1 — default: password login over the tunnel
/// only via a K2 edge attestation.
fn default_connect_login_ingress() -> String {
    ConnectLoginIngress::Edge.as_wire().to_string()
}

/// Parsed form of `connect_login_ingress` (S1). Unknown strings read as
/// `Edge` — the MOST restrictive mode — so a corrupt/hand-edited settings
/// file can never silently reopen the public login surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectLoginIngress {
    Edge,
    Any,
    Off,
}

impl ConnectLoginIngress {
    pub fn from_wire(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "edge" => Some(Self::Edge),
            "any" => Some(Self::Any),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Edge => "edge",
            Self::Any => "any",
            Self::Off => "off",
        }
    }
}

impl AppSettings {
    /// The effective tunnel password-login mode (fail-closed to `Edge`).
    pub fn connect_login_ingress(&self) -> ConnectLoginIngress {
        ConnectLoginIngress::from_wire(&self.connect_login_ingress)
            .unwrap_or(ConnectLoginIngress::Edge)
    }
}

/// PRD boot-status-ghost §2.3 — what `/boot-status` tells a caller with no
/// valid credential on a non-loopback ingress (tunnel, edge, front door,
/// LAN). Loopback and authed callers always get the full body.
///
/// - `Compat` (the 0.46.3 default): phase, protocol range, instanceId plus
///   the five fields old phones and desktops read without a token
///   (`version`, `features`, `serverId`, `publicHost`, `airgap.enabled`).
/// - `Ghost`: phase, protocol range and instanceId only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootStatusPublic {
    Compat,
    Ghost,
}

impl BootStatusPublic {
    /// The default for a box that never set the key. 0.46.3 ships
    /// `Compat`; the flip to `Ghost` (PRD Q1) changes only this line,
    /// because an unset key stays absent on disk (never written back).
    pub const DEFAULT: Self = Self::Compat;

    pub fn from_wire(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "compat" => Some(Self::Compat),
            "ghost" => Some(Self::Ghost),
            _ => None,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Compat => "compat",
            Self::Ghost => "ghost",
        }
    }
}

impl AppSettings {
    /// The effective public `/boot-status` mode. Unset → the release
    /// default ([`BootStatusPublic::DEFAULT`]); an unknown on-disk string
    /// (hand-edited; [`update`] rejects one) fails closed to `Ghost`.
    pub fn boot_status_public(&self) -> BootStatusPublic {
        match self.boot_status_public.as_deref() {
            None => BootStatusPublic::DEFAULT,
            Some(s) => BootStatusPublic::from_wire(s).unwrap_or(BootStatusPublic::Ghost),
        }
    }
}

/// 0.46.1 — the built-in completion chimes, synthesized in the renderer
/// (`src/renderer/lib/completion-sound.ts`, which keeps the same list).
/// The first is the default.
pub const COMPLETION_SOUNDS: &[&str] = &["chime", "soft", "pop", "ding", "tick"];

/// 50 = the loudness every install had before the volume setting.
fn default_completion_sound_volume() -> u8 {
    50
}

fn default_completion_sound() -> String {
    COMPLETION_SOUNDS[0].to_string()
}

/// Any JSON number → rounded and clamped to 0–100. Anything else (a
/// string, null, a hand-edited typo) → `None`.
fn completion_sound_volume_from(v: &serde_json::Value) -> Option<u8> {
    let n = v.as_f64()?;
    if !n.is_finite() {
        return None;
    }
    Some(n.round().clamp(0.0, 100.0) as u8)
}

/// Read path: a bad value falls back to the default, so one hand-edited
/// typo can never fail the whole settings parse ([`update`] refuses it).
fn de_completion_sound_volume<'de, D>(d: D) -> Result<u8, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(completion_sound_volume_from(&v).unwrap_or_else(default_completion_sound_volume))
}

/// Read path: an unknown sound name falls back to the default.
fn de_completion_sound<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v.as_str() {
        Some(name) if COMPLETION_SOUNDS.contains(&name) => name.to_string(),
        _ => default_completion_sound(),
    })
}

fn default_push_e2e() -> String {
    crate::push::e2e::PushE2eMode::DEFAULT.as_wire().to_string()
}

/// Read path: an unknown `pushE2E` falls back to the default.
fn de_push_e2e<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v.as_str().and_then(crate::push::e2e::PushE2eMode::from_wire) {
        Some(m) => m.as_wire().to_string(),
        None => default_push_e2e(),
    })
}

/// "Show Antigravity limits" starts on (as T3 Code),
/// except on macOS: off there until a signed-in run on a real Mac shows that
/// agy never asks for the Keychain when K2 starts it.
pub fn default_antigravity_limits() -> bool {
    !cfg!(target_os = "macos")
}

fn default_true() -> bool {
    true
}

/// The new k5 command's default: `k2_client::app_settings_view`'s, so the
/// daemon and the app read a file that leaves it out the same way.
pub const K5_CLI_BETA_DEFAULT: bool = k2_client::app_settings_view::K5_CLI_BETA_DEFAULT;

fn default_k5_cli_beta() -> bool {
    K5_CLI_BETA_DEFAULT
}

/// `k5CliDefaultApplied` is written only where the k5 program is the
/// default: brand k2's settings file stays as it was.
fn k5_cli_mark_unwritten(applied: &bool) -> bool {
    !K5_CLI_BETA_DEFAULT && !*applied
}

fn default_auto_prepare() -> bool {
    crate::deploy::AUTO_PREPARE_DEFAULT
}

fn default_countdown_theme() -> String {
    "rocket".to_string()
}

impl Default for TimerSettings {
    fn default() -> Self {
        Self {
            visible: true,
            countdown_enabled: true,
            countdown_theme: "rocket".to_string(),
            skip_memo: false,
            timezone: String::new(),
            custom_themes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default = "default_terminal")]
    pub terminal: TerminalSettings,
    #[serde(default)]
    pub keybindings: HashMap<String, String>,
    #[serde(default, alias = "projects")]
    pub project_settings: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub focus_groups_enabled: bool,
    #[serde(default)]
    pub active_focus_group_id: Option<String>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default = "default_true")]
    pub left_panel_open: bool,
    #[serde(default = "default_true")]
    pub right_panel_open: bool,
    #[serde(default = "default_left_panel_tab")]
    pub left_panel_active_tab: String,
    #[serde(default = "default_right_panel_tab")]
    pub right_panel_active_tab: String,
    #[serde(default = "default_left_panel_tabs")]
    pub left_panel_tabs: Vec<String>,
    #[serde(default = "default_right_panel_tabs")]
    pub right_panel_tabs: Vec<String>,
    /// Session-archive sweep threshold in days (0 = disabled). Sessions
    /// older than this are COPIED into `.k2/session-archive/` daily to
    /// outlive provider transcript reaping (~30d). See session_archive.rs.
    #[serde(default = "default_session_archive_days")]
    pub session_archive_days: u32,
    /// Deprecated: workspace layouts now stored in SQLite workspace_layouts table.
    /// Kept for deserialization compat with old settings.json files; skipped on write.
    #[serde(default, skip_serializing)]
    pub workspace_layouts: HashMap<String, serde_json::Value>,
    #[serde(default = "default_agent")]
    pub default_agent: String,
    /// 0.46.13: the server's default model per harness, keyed by
    /// the CLI's name (`claude`, `codex`, `grok`, `gemini`, `cursor-agent`,
    /// `pi`), e.g. `{"claude": "opus"}`. K2 passes it as the CLI's model
    /// flag on every fresh launch, under a workspace's own default
    /// ([`crate::workspace::model_splice`]), so what K2 starts never depends
    /// on the CLI's own saved default (a person's `/model` in a terminal
    /// writes that). A missing key = leave the CLI to choose. Owner or Admin
    /// to change (`settings_routes::REMOTE_ACCESS_KEYS`); [`update`] refuses
    /// an unknown harness or a model id that isn't one token, and drops a
    /// key set to "". Wire name `defaultModels`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub default_models: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub timer: TimerSettings,
    /// Always treated as on by product code; default true for new installs.
    /// Wire field retained so old settings.json still deserializes.
    #[serde(default = "default_true")]
    pub agentic_systems_enabled: bool,
    #[serde(default = "default_true")]
    pub keep_daemon_on_quit: bool,
    /// Ignored: no client reads or writes it. Whether the old background
    /// Claude token refresher is installed is `/cli/claude-auth/status`'s
    /// `schedulerInstalled`. Wire field retained so old settings.json still
    /// deserializes.
    #[serde(default)]
    pub claude_auth_auto_refresh: bool,
    #[serde(default)]
    pub last_active_project_id: Option<String>,
    #[serde(default)]
    pub last_active_workspace_id: Option<String>,
    /// P1.C — how many hours a workspace stays in the Active Bar after the
    /// user last interacted with it (Active-Bar rule 2). Persisted here so
    /// both `ActiveBar` and a future reaper read one source of truth.
    /// A typed field is required: `AppSettings` round-trips through
    /// `serde_json::from_value` on every `load`/`update`, which silently
    /// drops keys with no matching field — an untyped key would never
    /// persist. Defaults to 24 for old settings.json snapshots.
    #[serde(default = "default_active_window_hours")]
    pub active_window_hours: u32,
    /// User-set "your display name" — the name K2 agents recognize the
    /// OWNER by. Resolved server-side as the `from` attribution when the
    /// owner sends via the composer (`/cli/terminal/send-message`); the
    /// route NEVER reads `from` from the request body (D3). `None`/blank
    /// falls back to the literal `"owner"`. A typed `Option<String>` is
    /// required: `AppSettings` round-trips through `serde_json::from_value`
    /// on every `load`/`update`, which silently drops keys with no matching
    /// field — an untyped key would never persist.
    #[serde(default)]
    pub owner_display_name: Option<String>,
    /// 0.46.11 — the owner's IANA time zone, for times a person says in
    /// words: reminders (`--at 13:00`) and a mail check window. Empty or
    /// `None` = this box's own clock. Daemon-owned so a headless Linux box on
    /// UTC still gets the owner's 9 AM. 0.46.15: a NEW heartbeat schedule
    /// created without `--tz` stores this zone as its own `tz`
    /// (`heartbeats::when::default_schedule_zone`); schedules that exist
    /// keep the zone they have (often none: the box clock), and changing
    /// this setting never moves one. Admin floor, like every other
    /// server-wide setting that changes what agents do.
    #[serde(default)]
    pub owner_timezone: Option<String>,
    /// 0.46.11 — the Org Chart (prd-org-chart-v1): the tab, orgs, the
    /// daily bulletin and the night runs. **Default off.** Off, every
    /// `/cli/organization/*` route answers 409 `org_chart_off` and no feed
    /// line, AGENTS.md block or night run happens; nothing is deleted.
    /// Admin floor. Mirrored into `crate::org_chart::set_enabled`.
    #[serde(default)]
    pub org_chart: bool,
    /// 0.46.11 — the Org Chart's night, in the owner's timezone: when heads
    /// are woken to update their bulletins, the last call, and when the
    /// read marker's day starts. All within 22:00–07:00, in that order
    /// (checked on write). Admin floor.
    #[serde(default)]
    pub org_chart_night: OrgChartNight,
    /// Composer 1c (D4 / red-team H1) — per-host opt-in that lets a
    /// CONNECT-USER (role >= Member) instruct agents via the composer route
    /// `POST /cli/terminal/send-message`. The OWNER token is ALWAYS allowed
    /// regardless of this flag; this gates ONLY remote multi-user
    /// instruction. **Defaults OFF**: the composer route instructs an agent
    /// running `--dangerously-skip-permissions` (= full RCE), so a daemon
    /// must never accept connect-user instructions until the owner
    /// explicitly opts this host in. The gate is server-enforced
    /// (drain-then-403 in the dispatcher); the renderer-hide is
    /// defense-in-depth only. A typed `bool` is required: `AppSettings`
    /// round-trips through `serde_json::from_value` on every `load`/`update`,
    /// which silently drops keys with no matching field — an untyped key
    /// would never persist.
    ///
    /// PRD note: the PRD calls for a *per-workspace* opt-in; this app-level
    /// flag is the safe-default 1c implementation, with the per-workspace
    /// refinement tracked as follow-up. Default MUST stay OFF either way.
    #[serde(default)]
    pub allow_remote_instruct: bool,
    /// DNS K1 — per-host opt-in that lets agents manage DNS records
    /// (create/update/delete at the registrar / zone). **Defaults OFF**
    /// (deny-by-default): DNS mutation is a high-impact capability, so a
    /// daemon must never grant it until the owner explicitly opts this
    /// host in. A typed `bool` is required: `AppSettings` round-trips
    /// through `serde_json::from_value` on every `load`/`update`, which
    /// silently drops keys with no matching field — an untyped key would
    /// never persist.
    ///
    /// Wire name `dnsManageEnabled` (serde camelCase). Per-workspace
    /// refinement lives on `projects.dns_manage_enabled` (migration 0079);
    /// effective gate is `workspace::settings::dns_manage_allowed_for_path`
    /// (app master OR per-workspace, fail-closed).
    #[serde(default)]
    pub dns_manage_enabled: bool,
    /// C1 (0.40.45) — per-host opt-in that lets agents add/remove workspace
    /// connections (`k2 connections add|remove`, relations create/delete).
    /// **Defaults OFF** (deny-by-default): wiring workspaces is a high-impact
    /// trust decision, so a daemon must never grant it until the owner
    /// explicitly opts this host in. A typed `bool` is required: `AppSettings`
    /// round-trips through `serde_json::from_value` on every `load`/`update`,
    /// which silently drops keys with no matching field.
    ///
    /// Wire name `agentsCanCreateConnections` (serde camelCase). Per-workspace
    /// refinement lives on `projects.agents_can_create_connections`
    /// (migration 0085); effective gate is
    /// `workspace::settings::agents_can_create_connections_for_path`
    /// (app master OR per-workspace, fail-closed). Owner / Owner-role
    /// connect-user always bypass the gate.
    #[serde(default)]
    pub agents_can_create_connections: bool,
    /// Cross-server federation master switch (K2 Connect → Enable federation).
    /// Persisted app-level mirror of the `K2_FEDERATION` env var so the owner
    /// can turn federation on/off per-server from the UI without editing a
    /// launchd plist + restarting. `federation::enabled()` is true when EITHER
    /// the env var OR this flag is set. Default MUST stay OFF (dark by default).
    #[serde(default)]
    pub federation_enabled: bool,
    /// K2 compute nodes preview switch (Settings → "Compute nodes
    /// (preview)", prd-k2-compute-nodes-v1 CN30). Persisted mirror of the
    /// `K2_COMPUTE` env var; `compute::enabled()` is true when EITHER is
    /// set. Owner-only to change. Default MUST stay OFF.
    #[serde(default)]
    pub compute_preview: bool,
    /// One record per token for the usage percent
    /// (prd-usage-single-source-v1). Owner-only. On by default from 0.47.5:
    /// the daemon tests prove a woken pane's replayed snapshot, two panes
    /// taking turns on one token, and a session that started before a
    /// switch can't move the number; a real reset still reads 0; and a
    /// vendor check that overlapped a switch is never stored
    /// (`usage_store_tests`, `usage_live_single_tests`,
    /// `usage_refresh_tests`). Off = the old path (the shared file plus the
    /// per-token row), still served and tested with the switch off; it
    /// retires one release after this default ships (S7).
    #[serde(default = "default_true")]
    pub usage_single_record: bool,
    /// The 0.47.5 "one usage record by default" pass ran for this settings
    /// file, or a person set `usageSingleRecord` themselves (wire
    /// `usageSingleRecordDefaultApplied`, [`apply_usage_single_record_default`]).
    /// While true, nothing but a person changes `usageSingleRecord` again,
    /// so an owner's off sticks.
    #[serde(default)]
    pub usage_single_record_default_applied: bool,
    /// "Show Antigravity limits" (research-antigravity-usage-v1 §4A):
    /// the daemon runs the person's own `agy usage --json` (agy 1.5.22+) at
    /// most every 15 minutes, as the person, with their own sign-in, and
    /// shows the 5-hour and weekly limits in the usage bar. Never Google's
    /// endpoints, never agy's token. On by default, as T3 Code does,
    /// except on macOS ([`default_antigravity_limits`]);
    /// the Owner turns it on or off. Air-gap still wins.
    #[serde(default = "default_antigravity_limits")]
    pub usage_antigravity_limits: bool,
    /// "Read Antigravity token history" (§4B): the token ledger reads agy's
    /// per-conversation SQLite files on this computer (read-only) for the
    /// tokens page. Off by default; the Owner turns it on (an agent asks
    /// with an Admin card).
    #[serde(default)]
    pub usage_antigravity_tokens: bool,
    /// Agent names in Activity Monitor
    /// ([`crate::terminal::agent_process_name`]): new Claude Code sessions
    /// run from a hard link named after their agent, so the process shows
    /// as `corvina`, not `2.1.322`. Owner only. Off by default; off changes
    /// nothing about how agents launch. Mirrored into
    /// `agent_process_name::set_enabled`.
    #[serde(default)]
    pub agent_process_names: bool,
    /// CI on K2 Compute preview (prd-ci-on-compute-for-clients-v1; 0.46.10
    /// ships it dark): `k2 ci` and its loop, node rosters, lanes, seats,
    /// owner trust, signer pairing, lane secrets, receipt v2 on submit.
    /// Persisted mirror of `K2_CI`; [`crate::compute::ci_enabled`] also
    /// needs compute on. Owner-only to change. Default MUST stay OFF.
    #[serde(default)]
    pub ci_preview: bool,
    /// Voice rooms preview (prd-k2-voice-rooms-v1, lane B; vs-live §3):
    /// the K2 Admin Space, its rooms, the fixed default Space, the
    /// `/cli/voice/*` routes, the `voice-rooms-v1` feature and S6's
    /// auto-setup. Persisted mirror of `K2_VOICE_ROOMS`;
    /// [`crate::voice_preview::enabled`] is true when EITHER is set.
    /// Owner-only to change. Default MUST stay OFF: with it off nothing is
    /// created and nothing changes.
    #[serde(default)]
    pub voice_rooms_preview: bool,
    /// People and channels on Home (prd-home-people-channels-v1 §14.5,
    /// HP-1): the `/cli/home-chat/*` routes, the daemon's held person
    /// sessions and the `home-chat-v1` feature. It also brings the K5 Space
    /// up without the voice rooms preview (voice rooms still wait for that).
    /// Persisted mirror of `K2_HOME_CHAT`; [`crate::home_chat::enabled`] is
    /// true when EITHER is set. Owner only. Default MUST stay OFF while it
    /// is being built.
    #[serde(default)]
    pub home_chat: bool,
    /// Phone pushes for Home chat DMs, @mentions and replies
    /// (prd-home-chat-pushes-v1 §7): needs `home_chat`. Persisted mirror of
    /// `K2_HOME_CHAT_PUSH`. Owner only. Default OFF until proven.
    #[serde(default)]
    pub home_chat_push: bool,
    /// Message text in Home chat pushes (D6): the owner's server switch. It
    /// is the one switch behind Sew's `notifications.mgmt_preview`. Default
    /// ON: it only takes effect once `home_chat_push` is on,
    /// and the text is sealed to the person's own phone.
    #[serde(default = "default_true")]
    pub home_chat_push_previews: bool,
    /// Link previews (prd-link-previews-v1): whether this server fetches a
    /// page once to build the card for a link a person or agent sends.
    /// The owner's switch for the whole box. Default ON; off, the fetch
    /// route answers `previews_off` and a post's `"auto"` adds nothing.
    /// Wire name `linkPreviews`.
    #[serde(default = "default_true")]
    pub link_previews: bool,
    /// Board files preview (prd-board-tab-v1): the `/cli/board/file/*` routes
    /// and the `board-file-v1` feature. Owner only, off by default. Dogfood
    /// only: it doesn't turn on for customers until held edits survive a restart.
    #[serde(default)]
    pub board_file_preview: bool,
    /// New k5 command (Beta): the `k2` and `k5` commands run the k5 binary
    /// instead of the shell script, when this release has the binary and
    /// it is this release's (`k2_client::cli_install`, `crate::cli_stage`).
    /// Owner only. Off by default in brand k2; on by default in brand k5
    /// (0.47.0: [`K5_CLI_BETA_DEFAULT`], and a file K2 wrote
    /// is moved over once by [`apply_k5_cli_default`]). It changes only
    /// through `/cli/k5-cli`, which re-points the commands at once; a
    /// settings write refuses it. Wire name `k5CliBeta`.
    #[serde(default = "default_k5_cli_beta")]
    pub k5_cli_beta: bool,
    /// The 0.47.0 "k5 on by default" pass ran for this settings file (wire
    /// `k5CliDefaultApplied`, [`apply_k5_cli_default`]). While true, only
    /// the owner's `/cli/k5-cli` changes `k5CliBeta`, so a switch back to
    /// the script sticks. Only a build where the k5 program is the default
    /// (brand k5) writes it; brand k2's file never holds it. Neither a
    /// settings write nor a reset sets it.
    #[serde(default, skip_serializing_if = "k5_cli_mark_unwritten")]
    pub k5_cli_default_applied: bool,
    /// The setup checklist (prd-setup-checklist-v1): whether the app shows
    /// it. Owner only. Off by default, so an updating server keeps it off;
    /// a brand-new server's first boot writes it on
    /// ([`apply_new_server_defaults`]). The daemon only stores it and reports it as `enabled` on
    /// `GET /cli/first-run/status`; `k2 setup` prints the list either way.
    /// Wire name `setupChecklist`.
    #[serde(default)]
    pub setup_checklist: bool,
    /// Kessel at first run, and the Chief of Staff (prd-setup-checklist-v1
    /// §10): the "Meet Kessel" offer, the `chief_of_staff` row in place of
    /// `first_agent`, and the `/cli/first-run/kessel` and `chief-of-staff`
    /// routes. Owner only. Off by default, so an updating server keeps it
    /// off; a brand-new server's first boot writes it on
    /// ([`apply_new_server_defaults`]). Off, the routes answer 404
    /// `kessel_first_run_off`. Wire name
    /// `kesselFirstRun`.
    #[serde(default)]
    pub kessel_first_run: bool,
    /// Video in voice rooms: camera tiles, screen share and the camera
    /// picker in the desktop app's call panel. The daemon only stores and
    /// returns it; the desktop app reads it. On by default since Sew 0.8.2's
    /// plugin video; the owner can still turn it off.
    #[serde(default = "default_true")]
    pub video_rooms_preview: bool,
    /// Voice through the tunnel preview (lane A): the `tunnel` TURN tier,
    /// `frpc-voice` and the cert `turn-tunnel` request. Persisted mirror of
    /// `K2_VOICE_TUNNEL` ([`crate::voice_rooms::tunnel_enabled`]).
    /// Owner-only. Default MUST stay OFF.
    #[serde(default)]
    pub voice_tunnel_preview: bool,
    /// How many voice rooms this server hosts (PRD §3.1 `voice.rooms.count`):
    /// 0–10, default 1. Owner or Admin. [`update`] refuses anything else.
    #[serde(default = "default_voice_rooms_count")]
    pub voice_rooms_count: u32,
    /// How compute auto-placement ranks the nodes that fit (no node named,
    /// prd-compute-auto-placement-v1 §8, CP-A18): `v2` (the default: load
    /// bands, a warm slot worth one band, bursts spread) or `v1` (the
    /// 0.46.5 order, kept until v2 is proven). Owner-only to change
    /// (`k2 compute placement v1|v2`); [`update`] refuses anything else.
    #[serde(default = "default_compute_placement")]
    pub compute_placement: String,
    /// Permission cards (Beta), Settings → Access → Permission Cards
    /// (prd-agent-settings-cards-v1 §2.1): the global switch. Persisted
    /// mirror of `K2_PERMISSION_CARDS` (force-on);
    /// `permission::gate::server_on()` is true when EITHER is set.
    /// Owner-only to change. **Default ON** from 0.46.11 (owners
    /// grant each agent from its workspace settings
    /// without hunting for this switch first). It only lets an agent whose
    /// own "Let this agent ask for permission" is on ask; a person still
    /// allows every card. An existing server is moved over once by
    /// [`apply_permission_cards_default`].
    #[serde(default = "default_true")]
    pub permission_cards: bool,
    /// The 0.46.11 "permission cards on by default" pass ran for this
    /// settings file, or a person set `permissionCards` themselves (wire
    /// `permissionCardsDefaultApplied`). While true, nothing but a person
    /// ever changes `permissionCards` again, so an owner's off sticks.
    /// Owner-only to send.
    #[serde(default)]
    pub permission_cards_default_applied: bool,
    /// Who agents' permission cards go to when the agent names no one
    /// (`k2 permission request … --to`), 0.46.16 (wire
    /// `permissionApprovers`). Empty (the default): every owner or admin who
    /// may answer, as before. Else only these: Connect logins that are an
    /// Owner or Admin, or `owner` (the owner token's person). A card whose
    /// floor none of them meets goes to `owner`. It narrows who is asked
    /// (the card's Allow, the push, the Tickets item, "Waiting on you"),
    /// never who may answer. Owner-only to change; [`check_permission_approvers`].
    #[serde(default)]
    pub permission_approvers: Vec<String>,
    /// "Cards agents send their person" (prd-permission-card-tiers-v1 §3.1,
    /// wire `generalCards`): the server's general-tier switch. An agent may
    /// ask its own person a choice, a secret and similar questions about
    /// the person's own things while this and the agent's
    /// own `agents_can_ask_person` (0339, default on) are on. Owner-only to
    /// change. **Default ON**, with no write pass: a person's off is stored
    /// and sticks. Read only while [`Self::card_tiers`] is on.
    #[serde(default = "default_true")]
    pub general_cards: bool,
    /// The card tiers switch (wire `cardTiers`, env force-on
    /// `K2_CARD_TIERS=1`; prd-permission-card-tiers-v1 §3.1, S10).
    /// **Default ON** from 0.46.20: general cards and admin permission
    /// cards, each with its own switch for the server and for each agent.
    /// Off: K2 behaves as before the tiers (choices and secrets ungated,
    /// one switch pair), except that every card answer is written to the
    /// answer record. Owner-only, not in Settings (an escape hatch). An
    /// existing server is moved over once by [`apply_card_tiers_default`].
    /// On the retirement ledger: removed in 0.47.x.
    #[serde(default = "default_true")]
    pub card_tiers: bool,
    /// The 0.46.20 "two kinds of card on by default" pass ran for this
    /// settings file, or a person set `cardTiers` themselves (wire
    /// `cardTiersDefaultApplied`). While true, nothing but a person ever
    /// changes `cardTiers` again, so an owner's off sticks. Owner-only.
    #[serde(default)]
    pub card_tiers_default_applied: bool,
    /// Cards for one person (`k2 thread ask --for`, `k2 thread secret
    /// --person`; wire `cardForPreview`, prd-permission-card-tiers-v1 §5,
    /// §15). Owner-only, **default off**, not in Settings: a preview until
    /// the Steward's R3/R4/R5/R9 land (0.47.x). Off, a card for one person
    /// is refused (409 `card_for_off`), never posted for everyone. Read
    /// only while [`Self::card_tiers`] is on.
    #[serde(default)]
    pub card_for_preview: bool,
    /// Garden access lists, Settings → Gardens (prd-garden-access-v1 G0):
    /// one list per Garden of the agents who may edit it, and each Garden's
    /// History. Wire `gardenAccess`. **Always true from 0.46.3** (no
    /// on/off switch): [`load`] reports true whatever an
    /// older file stored, and [`update`] refuses `false`. Kept on the wire
    /// so a client can tell a 0.46.3+ daemon from an older one.
    #[serde(default = "default_true")]
    pub garden_access: bool,
    /// The App runtime switch, Settings → Apps → This server → "Apps
    /// (beta)" (wire `apps`; 0.46.2 and older wrote `appsPreview`, which
    /// [`normalize_legacy_apps`] maps). Persisted mirror of `K2_APPS`
    /// (force-on); `deploy::enabled()` is true when EITHER is set.
    /// Owner-only to change. **Default ON** since 0.46.3:
    /// it opens the guarded container path, the owner-approved
    /// process exception and the read/setup routes. It never opens the
    /// unwalled process engine: that is [`Self::apps_process_engine`].
    #[serde(default = "default_true")]
    pub apps: bool,
    /// The unwalled stage-1 **process engine** (App code as the daemon's
    /// user, no wall): a separate owner-only opt-in (wire
    /// `appsProcessEngine`; `K2_APPS_PROCESS=1` is the env force-on).
    /// **Default OFF.** For dev machines and K2's own preview boxes; the
    /// one-time migration from `appsPreview: true` (or `K2_APPS=1` at the
    /// time) carries an owner's earlier preview opt-in over.
    #[serde(default)]
    pub apps_process_engine: bool,
    /// 0.46.3: K2 prepares this Linux box for walled Apps by itself after
    /// an update (Podman bundle where the distro's is < 5, the k2app user,
    /// the nft table, AppArmor, the App engine), through the root helper
    /// the owner installed (wire `appsAutoPrepare`; `K2_APPS_AUTO_PREPARE`
    /// overrides). Owner-only. Default [`crate::deploy::AUTO_PREPARE_DEFAULT`].
    #[serde(default = "default_auto_prepare")]
    pub apps_auto_prepare: bool,
    /// 0.46.4 (prd-app-runtime-update-continuity-v1 R5): at every boot K2
    /// installs the `k2-app-engine` that matches its own version, through
    /// the root helper, when an engine is installed (wire `appsEngineHeal`;
    /// `K2_APP_ENGINE_HEAL=off` forces it off). Owner-only. Default ON.
    #[serde(default = "default_true")]
    pub apps_engine_heal: bool,
    /// 0.40.43 (1c) — public `/v1` API master switch (K2 Connect → Enable
    /// public API). Persisted app-level mirror of the `K2_API` env flag so
    /// the owner can flip the external `/v1` surface per-server from Settings
    /// without editing a launchd plist / systemd drop-in + restarting the
    /// daemon. The daemon's `misc_routes::api_enabled()` gate is true when
    /// EITHER the env flag OR this setting is on (env stays a valid force-on
    /// override for headless boxes — a hosted box's systemd drop-in keeps working).
    /// The gate consults the [`api_enabled_setting`] runtime mirror PER
    /// REQUEST, so the Settings toggle takes effect live — no restart, no
    /// confirm+reboot dialog. Default MUST stay OFF (surface dark by
    /// default). A typed `bool` is required: `AppSettings` round-trips
    /// through `serde_json::from_value` on every `load`/`update`, which
    /// silently drops keys with no matching field.
    #[serde(default)]
    pub api_enabled: bool,
    /// Postal (Beta, prd-postal-in-k2-v1 S3): let this server's agents have
    /// friends on the Postal network. The owner's switch, **default OFF**:
    /// while off every `/cli/postal/*` route answers `postal_off` (but the
    /// switch itself and `link-p5`) and clients hide the Postal tab. The
    /// daemon mirrors it in `crate::postal::set_enabled`.
    #[serde(default)]
    pub postal_enabled: bool,
    /// Who accepts a Postal friend request: the
    /// Owner, and Admins too when the Owner turns this on. Default OFF.
    #[serde(default)]
    pub postal_admins_may_accept: bool,
    /// MasterControl air-gap: refuse Connect/cert/GitHub. Default OFF.
    /// Env `K2_AIRGAP` wins (garbage → on). Typed so the key survives
    /// the load/update round-trip (unknown keys are dropped).
    #[serde(default)]
    pub airgap: bool,
    /// Bind the HTTP listener on `0.0.0.0` (LAN). Default OFF (loopback).
    /// Env `K2_LISTEN=lan` wins (garbage → loopback). Typed so the key
    /// survives the load/update round-trip.
    #[serde(default)]
    pub listen_lan: bool,
    /// Where the server's saved LLM logins are kept
    /// (prd-llm-logins-in-vault-v1 §5): `files` | `vault`. Empty = the
    /// default (`files` in 0.46.6). Changes only through
    /// `POST /cli/llm/accounts/storage/set` (Owner or Admin, audited);
    /// `K2_LLM_ACCOUNTS_STORAGE` in the daemon's env wins. Never written
    /// while unset, so an untouched settings.json stays byte-identical.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub llm_accounts_storage: String,
    /// Settings → General → "Allow cloning agents to people's personal
    /// computers" (prd-clone-carries-threads-and-vault-v1 §4.2, D2:
    /// **defaults ON**, so today's behaviour
    /// holds until the owner restricts it). When off, the clone doors that
    /// hand a bundle to a person's computer (`clone/pack`, and `clone/bundle`
    /// called by a login) refuse Admin/Member logins with
    /// `clone_personal_computers_off`; the owner token and Owner-role logins
    /// are never blocked. Owner-only to change (`OWNER_ONLY_KEYS`); read per
    /// request by the daemon's clone gate. Typed so the key survives the
    /// load/update round-trip.
    #[serde(default = "default_true")]
    pub allow_clone_personal_computers: bool,
    /// Remote Session Layer 0 — master switch for remote shell/PTY sessions
    /// driven over Connect / API. **Defaults OFF** (fail-closed): independent
    /// of grants; when this is off, every remote-session drive attempt is
    /// denied with `REMOTE_SESSIONS_DISABLED` and audited. A typed `bool` is
    /// required: `AppSettings` round-trips through `serde_json::from_value`
    /// on every `load`/`update`, which silently drops keys with no matching
    /// field — an untyped key would never persist.
    ///
    /// Wire name `remoteSessionsEnabled` (serde camelCase).
    #[serde(default)]
    pub remote_sessions_enabled: bool,
    /// Hosted web client Layer 0 — master switch for browser access via
    /// the edge-served SPA (`<sub>.app.k2.dev` / local Caddy). **Defaults
    /// ON** (product default — PRD §6.7 / §9.4): the web client is a
    /// headline feature and the tunnel already exposes token-gated
    /// `/cli/*`; this toggle lets an owner shut the browser door without
    /// disabling CLI/desktop query-token clients. When OFF, the daemon
    /// rejects data-plane requests that look like the web client
    /// (`X-K2-Client: web`, `k2_session` cookie, or Host contains
    /// `.app.k2.dev`) with teaching code `WEB_CLIENT_DISABLED` — distinct
    /// from `REMOTE_SESSIONS_DISABLED`. Unauthenticated `/boot-status`
    /// stays up and advertises `webClient.enabled` so the loader does not
    /// look dead. A typed `bool` is required: `AppSettings` round-trips
    /// through `serde_json::from_value` on every `load`/`update`, which
    /// silently drops keys with no matching field — an untyped key would
    /// never persist.
    ///
    /// Wire name `webClientEnabled` (serde camelCase).
    #[serde(default = "default_true")]
    pub web_client_enabled: bool,
    /// prd-daemon-activity-and-thread-working-v1 Q2 — whether the daemon
    /// keeps K2's lifecycle hooks registered in the agent CLIs' configs
    /// (`~/.claude/settings.json`, Cursor, Gemini). **Default ON.** Off →
    /// the installer removes K2's entries (and only K2's) on its next pass,
    /// the same as `k2 hooks uninstall`. No UI; set it with
    /// `k2 settings` / `POST /cli/settings/update {"agentHooks": false}`.
    /// Wire name `agentHooks`.
    #[serde(default = "default_true")]
    pub agent_hooks: bool,
    /// PRD connect-login-edge-only S1 — who may password-login over the
    /// PUBLIC tunnel ingress: `"edge"` (default: only requests carrying a
    /// valid K2 edge attestation), `"any"` (pre-PRD behaviour; for
    /// self-hosters not behind the K2 edge), `"off"` (never over the
    /// tunnel; local/LAN login + tokens still work). Owner-only
    /// (`REMOTE_ACCESS_KEYS`). Unknown values fail closed to `edge` at
    /// read time ([`AppSettings::connect_login_ingress`]) and are
    /// rejected by [`update`]. Wire name `connectLoginIngress`.
    #[serde(default = "default_connect_login_ingress")]
    pub connect_login_ingress: String,
    /// 0.46.6: the K2 Connect account server's base URL (k2.dev sign-in,
    /// purchased subdomains, the subdomain lease). Empty (the default, and
    /// never written while empty) = the built-in server
    /// ([`crate::connect_db::DEFAULT_URL`]). `K2_CONNECT_DB_URL` in the
    /// env wins. Owner-only: it decides where account passwords go.
    /// Resolved in ONE place, [`crate::connect_db::base`]; [`update`]
    /// refuses a value [`crate::connect_db::normalize`] refuses and
    /// stores the normalized form. Wire name `connectDbUrl`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connect_db_url: String,
    /// PRD boot-status-ghost §2.3 — the public `/boot-status` view:
    /// `"compat"` | `"ghost"`. `None` = never set → the release default
    /// ([`BootStatusPublic::DEFAULT`]), kept absent on disk so a later
    /// default flip reaches every box that never chose. Owner/Admin only
    /// (`REMOTE_ACCESS_KEYS`). Wire name `bootStatusPublic`; `null` resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_status_public: Option<String>,
    /// F4 — play a soft chime when an agent finishes while its pane
    /// isn't being watched. **Defaults ON**. A typed `bool` is required:
    /// `AppSettings` round-trips through `serde_json::from_value` on
    /// every `load`/`update`, which silently drops keys with no matching
    /// field — an untyped key would never persist (the pre-typed
    /// deep-merge left this flag stuck at the renderer default).
    ///
    /// Wire name `completionSoundEnabled` (serde camelCase). Per-workspace
    /// mute lives on `projects.completion_sound_enabled` (migration 0101);
    /// the renderer AND-gates both.
    #[serde(default = "default_true")]
    pub completion_sound_enabled: bool,
    /// 0.46.1 — loudness of the completion chime, 0–100.
    /// **Default 50 = the pre-0.46.1 loudness** (the renderer maps 50 to
    /// the old peak gain, 100 to 3× it, 0 to silence), so nothing
    /// changes for existing users. Global only; per-workspace bells stay
    /// on/off. Numbers are rounded and clamped to 0–100; anything else on
    /// disk reads as the default ([`de_completion_sound_volume`]) and is
    /// refused by [`update`]. Wire name `completionSoundVolume`.
    #[serde(
        default = "default_completion_sound_volume",
        deserialize_with = "de_completion_sound_volume"
    )]
    pub completion_sound_volume: u8,
    /// 0.46.1 — which synthesized chime plays: one of
    /// [`COMPLETION_SOUNDS`] (default `"chime"`, the pre-0.46.1 sound).
    /// An unknown name on disk reads as the default
    /// ([`de_completion_sound`]); [`update`] refuses one. Wire name
    /// `completionSound`.
    #[serde(
        default = "default_completion_sound",
        deserialize_with = "de_completion_sound"
    )]
    pub completion_sound: String,
    /// Companion C4 (prd-companion-v2 §4) — the mobile-push relay
    /// gateway base URL (e.g. `https://push.k2.dev`). Env override:
    /// `K2_PUSH_GATEWAY_URL`. **`None`/blank = push is DORMANT**: the
    /// `push::K2Cloud` adapter is never constructed and dispatch is a
    /// startup no-op — the shipped-but-inactive state until the relay
    /// gateway is deployed. Typed `Option<String>` required (the
    /// `load`/`update` round-trip drops untyped keys, see above).
    #[serde(default)]
    pub push_gateway_url: Option<String>,
    /// Companion C4 — the shared gateway token `K2Cloud` presents to
    /// `POST <gateway>/push/dispatch`. Env override:
    /// `K2_PUSH_GATEWAY_TOKEN`. Both URL and token must be set for
    /// push to leave dormancy.
    #[serde(default)]
    pub push_gateway_token: Option<String>,
    /// The control-host fallback switch (`k2_core::control_hosts`). Off
    /// (default): each control endpoint (Connect, the cert broker, the
    /// push gateway, the default relay) is its one compiled-in host, as
    /// before. On: when that host fails to connect, its k5 twin
    /// (`hosts::*_FALLBACKS`) is tried next. Wire name
    /// `controlHostFallback`; the command lines read the same key from
    /// this file. Owner only.
    #[serde(default)]
    pub control_host_fallback: bool,
    /// Thread push message previews, server-wide (0.46.1). On (default):
    /// each phone's own `previews` choice decides whether its lock screen
    /// shows the start of an agent's message. Off: every phone gets the
    /// generic body ("New message in Thread"). Owner/Admin only to change
    /// (`REMOTE_ACCESS_KEYS` in settings_routes). PRIVACY: a preview passes
    /// through K2's push relay and Apple (APNs) or Google (FCM).
    #[serde(default = "default_true")]
    pub push_message_previews: bool,
    /// End-to-end encrypted pushes (prd-e2e-push-v1 rev 2 §4a, 0.46.3):
    /// `off` | `sealed-when-supported` (default) | `sealed-only`. Owner
    /// only (`OWNER_ONLY_KEYS`, `k2 push e2e`). It changes nothing for a
    /// phone without a registered key; `off` is the instant rollback to
    /// today's pushes. An unknown value on disk reads as the default
    /// ([`de_push_e2e`]); [`update`] refuses one. Wire name `pushE2E`.
    #[serde(rename = "pushE2E", default = "default_push_e2e", deserialize_with = "de_push_e2e")]
    pub push_e2e: String,
    /// Owner-linked accounts (prd-thread-push-notifications-v1):
    /// Connect usernames that ARE the server owner, e.g. the
    /// login the owner's phone uses. They resolve to the person key
    /// `owner` for notification prefs, coalescing and the push
    /// `principal` — IDENTITY only, never privilege (their role is
    /// unchanged). Written only by `POST /cli/owner/accounts` with the
    /// owner daemon token; `settings/update` refuses the key.
    #[serde(default)]
    pub owner_accounts: Vec<String>,
    /// The owner's chosen person colour (0.46.0): any `#rrggbb`
    /// (`person_color::normalize`), or `None` for Automatic (the hash of
    /// `"owner"`). Owner-linked logins show it too. Written only by
    /// `POST /cli/people/color`; `settings/update` refuses the key.
    #[serde(default)]
    pub owner_color: Option<String>,
    /// 0.46.0 (`k2_core::person_name::carry_over_owner_display_name`):
    /// the old `ownerDisplayName` was moved onto the owner's linked
    /// account once (or there was nothing to move). Set by the daemon
    /// only; `settings/update` refuses the key.
    #[serde(default)]
    pub owner_display_name_carried: bool,
    /// 0.46.0 "Your account" setup prompt
    /// (`k2_core::owner_account_prompt`): `dismissedVersion` is the
    /// version where the owner chose "Not now"; the prompt asks again
    /// after the version changes. Written only by
    /// `POST /cli/owner/account-prompt/dismiss`; `settings/update` refuses
    /// the key.
    #[serde(default)]
    pub owner_account_prompt: crate::owner_account_prompt::OwnerAccountPrompt,
    /// K2 Mail (prd-email-server-v1 §12 / D4) — the GLOBAL default
    /// agent-send gating mode: `off` (default) | `approval` | `on`.
    /// Per-workspace `projects.mail_agent_send` (migration 0075)
    /// overrides it; the effective resolver is
    /// `workspace::settings::mail_agent_send_for_path`, which
    /// fail-closes to "off" on any unknown stored value. A typed field
    /// is required: `AppSettings` round-trips through
    /// `serde_json::from_value` on every `load`/`update`, which
    /// silently drops keys with no matching field — an untyped key
    /// would never persist.
    #[serde(default = "default_mail_agent_send")]
    pub mail_agent_send: String,
    /// K2 Mail (prd-email-server-v1 §12 / D6) — the GLOBAL default
    /// address cap per agent (0 = unlimited). Per-workspace
    /// `projects.mail_address_cap` overrides it; effective resolver:
    /// `workspace::settings::mail_address_cap_for_path`.
    #[serde(default = "default_mail_address_cap")]
    pub mail_address_cap: u32,
    /// GLOBAL default mailbox disk quota in bytes for new mints
    /// (**0 = unlimited**). Per-workspace `projects.mail_quota_bytes`
    /// overrides it; effective resolver:
    /// `workspace::settings::mail_quota_bytes_for_path`. Passed through
    /// to Stalwart `maxDiskQuota`.
    #[serde(default = "default_mail_quota_bytes")]
    pub mail_quota_bytes: u64,
    /// GLOBAL default mailbox message cap for new mints
    /// (**0 = unlimited**). Per-workspace `projects.mail_quota_messages`
    /// overrides it; effective resolver:
    /// `workspace::settings::mail_quota_messages_for_path`. Passed
    /// through to Stalwart `maxEmails`.
    #[serde(default = "default_mail_quota_messages")]
    pub mail_quota_messages: u64,
    /// Live docs (Markdown multiplayer v1): memory budget for loaded docs on
    /// this box, in MiB (default 256; 0 means the default). Read at daemon
    /// boot; `K2_DOCS_MEMORY_MIB` overrides it. Shown by `GET /cli/docs/pool`.
    #[serde(default = "default_docs_memory_budget_mib")]
    pub docs_memory_budget_mib: u64,
    /// Live docs (kit v0.23.0): "Save every change immediately" (Settings →
    /// Cores → Multiplayer). Off (the default): the docs store groups its
    /// saves, one wait for the disk per 32 changes or 100 ms, and makes them
    /// durable at once on an explicit save, a tab's close or switch-away, and
    /// when idle; a disk failure can lose the last fraction of a second. On:
    /// every change waits for the disk before it returns. Read when the
    /// store opens, so it takes effect after K2 restarts. Owner only
    /// (`settings_routes::OWNER_ONLY_KEYS`).
    #[serde(default)]
    pub docs_save_immediately: bool,
    /// "Let other K5-family apps sign in" (0.46.20, Settings → Connect).
    /// Off (the default, in every brand: no brand file can turn it on):
    /// the server behaves as before. On: `/boot-status` tells another
    /// brand's K5-family app where this server's sign-in address is, and a
    /// login through that address from another brand's app is let in (its
    /// session is marked; turning this off ends those sessions). The
    /// server's own accounts and roles still decide everything. Owner
    /// only, and on only with the desktop confirm
    /// (`settings_routes::OWNER_ONLY_KEYS`, k2-daemon `cross_brand_clients`).
    #[serde(default)]
    pub cross_brand_clients: bool,
    /// Two-step sign-in for Connect logins (0.47.2 M1, dark). Off (the
    /// default): sign-in is as before and the `/cli/auth/mfa/*` routes
    /// answer 404. On: a login with an authenticator set up gets a second
    /// step after its password, and a login may set one up. Owner only
    /// (`settings_routes::OWNER_ONLY_KEYS`). Not to be turned on until the
    /// gates in `prd-sso-mfa-m1-0472.md` §7 are met.
    #[serde(default)]
    pub connect_mfa: bool,
    /// Doc exports (`k2 doc export`, vs-live §2 step 7, §3.3): each export
    /// worker's wall time in seconds (0 = the default, 300).
    #[serde(default)]
    pub docs_export_wall_secs: u64,
    /// Each export worker's memory cap in MiB (0 = the default, 1024).
    #[serde(default)]
    pub docs_export_memory_mib: u64,
    /// Largest export output in MiB (0 = the default, 512).
    #[serde(default)]
    pub docs_export_max_output_mib: u64,
    /// Export workers running at once on this box (0 = the default, 2).
    #[serde(default)]
    pub docs_export_workers: u64,
    /// Settings → Cores → Multiplayer (prd-multiplayer-cores-settings-v1
    /// §2.1): which multiplayer cores are on for this box, by id
    /// ([`crate::docs_cores::CORES`]), e.g. `{"markdown": true}`. **A missing
    /// key is off**, so a box that updates starts with every core off. While
    /// a core is off the daemon opens no live doc of that kind (`core_off`).
    /// Owner or Admin to change ([`update`] refuses an unknown id or a
    /// non-boolean); never an agent.
    #[serde(default)]
    pub multiplayer_cores: std::collections::BTreeMap<String, bool>,
    /// K2 Mail S2 (prd-email-server-v1 §11.1.2) — the GLOBAL default
    /// mail domain agents mint on when they don't name one. Stored in
    /// NORMALIZED form (lowercase punycode A-label; the write path
    /// runs `mail_domain::normalize_mail_domain`). Empty (the default)
    /// = "the first Verified domain" — resolved at read time by
    /// `k2-daemon mail::domains::default_domain`, which also falls
    /// back to first-verified when the configured value is no longer
    /// a Verified domain. A typed field is required: `AppSettings`
    /// round-trips through `serde_json::from_value` on every
    /// `load`/`update`, which silently drops unknown keys.
    #[serde(default)]
    pub mail_default_domain: String,
    /// K2 Mail BYO OAuth (S1 — bring-your-own OAuth client) — the
    /// owner's OWN Google/Gmail OAuth client id, used INSTEAD of the
    /// baked default at link/refresh time when non-empty. A client id
    /// is PUBLIC (not a secret); the paired Gmail client SECRET lives
    /// in the daemon vault (`mail::oauth_config`), NEVER here and never
    /// in any DB column. Empty (the default) = use the baked default.
    /// A typed field is required: `AppSettings` round-trips through
    /// `serde_json::from_value` on every `load`/`update`, which silently
    /// drops keys with no matching field — an untyped key would never
    /// persist.
    #[serde(default)]
    pub mail_oauth_gmail_client_id: String,
    /// K2 Mail BYO OAuth (S1) — the owner's OWN Microsoft/Azure PUBLIC
    /// client id, used instead of the baked default when non-empty.
    /// Microsoft device-code is a TRUE public client: there is NO client
    /// secret, ever (the set route rejects one). Empty = baked default.
    #[serde(default)]
    pub mail_oauth_microsoft_client_id: String,
    /// K2 Mail OAuth v2 (MCS1) — the Microsoft identity-platform authority
    /// the box links through: `common` (any work or personal account),
    /// `organizations`, `consumers`, or one tenant (a GUID or a verified
    /// domain such as `contoso.onmicrosoft.com`). A single-tenant BYO app
    /// registration needs its own tenant here (`/common` refuses it).
    /// Empty (the default) = `common`. Non-secret; set with
    /// `k2 mail oauth-config set --provider microsoft --tenant <t>`.
    #[serde(default)]
    pub mail_oauth_microsoft_tenant: String,
    /// K2 Mail MCS3 — the per-box switch for calendars on LINKED inboxes
    /// (Microsoft 365 now, Google later). `true` (the default) lets agents
    /// with a grant use the linked account's calendar through
    /// `k2 calendar`; `false` answers `capability_missing` /
    /// `owner_disabled` on every linked calendar verb. Hosted calendars
    /// keep their own switch (`k2 hostmail calendar enable|disable`).
    /// Owner-only: `k2 mail link calendars on|off`.
    #[serde(default = "default_linked_calendars")]
    pub linked_calendars: bool,
    #[serde(default)]
    pub editor: EditorSettings,
    /// Style System P3 — the user's Style selection (style / palette /
    /// scheme / gaps), daemon-canonical with a renderer localStorage
    /// mirror for the pre-connect first paint. A typed struct is
    /// required: `AppSettings` round-trips through
    /// `serde_json::from_value` on every `load`/`update`, which silently
    /// drops keys with no matching field — an untyped key would never
    /// persist.
    #[serde(default)]
    pub style: StyleSettings,
    /// Heartbeat wake scheduler — controls whether/how often launchd
    /// wakes the laptop to fire agent heartbeats.
    #[serde(default)]
    pub wake_scheduler: WakeSchedulerSettings,
    /// Heartbeat S6 — the top-bar Keep awake control. Daemon-owned so it
    /// holds with no client attached. Lid closed on battery reuses
    /// `wake_scheduler.wake_on_battery` ("Also on battery", D12).
    #[serde(default)]
    pub keep_awake: KeepAwakeSettings,
    /// Settings → Tickets (0.45.4): the server-wide rules on agent
    /// tickets. Owner/Admin only to change (`settings_routes`
    /// `REMOTE_ACCESS_KEYS` lists `tickets`; the dedicated route is
    /// `POST /cli/tickets/settings`). Read per ticket by
    /// `feedback_brief::ticket_rules`.
    #[serde(default)]
    pub tickets: TicketSettings,
    /// K5 compliance (build-k5-report-card-r0-v1 §8). Off by default: only
    /// the Owner turns the SOC 2 report card's evidence collection on.
    #[serde(default)]
    pub compliance: ComplianceSettings,
}

/// Settings → Logs → Compliance (build-k5-report-card-r0-v1 §8).
///
/// **Off by default.** While `enabled` is false no scheduler runs, nothing
/// is written to `~/.k2/compliance/` (the folder isn't created), and the
/// report card can only be shown from an on-demand, in-memory run. Only the
/// Owner turns it on or off (the Owner-only setting route is a later item);
/// turning it off stops the scheduler and keeps the stored evidence.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceSettings {
    /// Collect and keep evidence on a schedule. Default false.
    #[serde(default)]
    pub enabled: bool,
    /// Retention target for logs and evidence, in days. Default 365 (PRD
    /// §8.2.1). Evidence is kept `max(365, retentionDays)` days.
    #[serde(default = "default_compliance_retention_days")]
    pub retention_days: u32,
    /// Days an OS security update may wait before it is a gap. Default 14
    /// (PRD §6.3 CC7.1).
    #[serde(default = "default_compliance_os_patch_days")]
    pub os_patch_days: u32,
}

/// `compliance.retentionDays` bounds (inclusive).
pub const COMPLIANCE_RETENTION_DAYS_RANGE: (u32, u32) = (30, 3650);
/// `compliance.osPatchDays` bounds (inclusive).
pub const COMPLIANCE_OS_PATCH_DAYS_RANGE: (u32, u32) = (1, 90);

fn default_compliance_retention_days() -> u32 {
    365
}

fn default_compliance_os_patch_days() -> u32 {
    14
}

// Not derive(Default): that would give 0 days.
impl Default for ComplianceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            retention_days: default_compliance_retention_days(),
            os_patch_days: default_compliance_os_patch_days(),
        }
    }
}

impl ComplianceSettings {
    /// How long evidence is kept: `max(365, retentionDays)`, so lowering the
    /// target never deletes evidence early (§2.6, §8).
    pub fn evidence_retention_days(&self) -> u32 {
        self.retention_days.max(crate::compliance::store::MIN_RETENTION_DAYS)
    }
}

/// Settings → Tickets: the brief rule, the assignee rule and the default
/// assignee for agent tickets. Rules are `off | warn | require`; both
/// default to `warn` (the 0.43.2 behaviour), so nothing changes until the
/// owner flips one. [`update`] refuses any other string.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TicketSettings {
    /// "Require an HTML brief" on agent tickets.
    #[serde(default = "default_ticket_rule")]
    pub brief_policy: String,
    /// "Require an assignee" on agent tickets.
    #[serde(default = "default_ticket_rule")]
    pub assignee_policy: String,
    /// Who an agent ticket with no `--assign` goes to: `owner` or a
    /// Connect username. Empty = nobody (the default; today's behaviour).
    #[serde(default)]
    pub default_assignee: String,
}

fn default_ticket_rule() -> String {
    crate::feedback_brief::DEFAULT_TICKET_RULE.as_wire().to_string()
}

impl Default for TicketSettings {
    fn default() -> Self {
        Self {
            brief_policy: default_ticket_rule(),
            assignee_policy: default_ticket_rule(),
            default_assignee: String::new(),
        }
    }
}

fn default_compute_placement() -> String {
    crate::compute::PlacementPolicy::V2.as_wire().to_string()
}

fn default_voice_rooms_count() -> u32 {
    crate::voice_rooms::ROOMS_DEFAULT
}

/// Heartbeat S6 — Keep awake: Off / While agents are working / Always.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAwakeMode {
    Off,
    /// Hold while any session is `working`, then a short grace.
    Working,
    Always,
}

impl KeepAwakeMode {
    pub fn as_wire(self) -> &'static str {
        match self {
            KeepAwakeMode::Off => "off",
            KeepAwakeMode::Working => "working",
            KeepAwakeMode::Always => "always",
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        match s {
            "off" => Some(KeepAwakeMode::Off),
            "working" => Some(KeepAwakeMode::Working),
            "always" => Some(KeepAwakeMode::Always),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeepAwakeSettings {
    /// `off` | `working` | `always`. [`update`] refuses anything else.
    #[serde(default = "default_keep_awake_mode")]
    pub mode: String,
    /// 0.43.0 only: the admin dialog for the lid-closed part was
    /// declined. Kept so old files still read (vs-live V14); since the
    /// power-helper PRD S1 a mode change never shows a dialog, so nothing
    /// reads it and status always reports `false`.
    #[serde(default)]
    pub lid_dialog_declined: bool,
    /// "Also with the lid closed" (power-helper PRD S1). `None` = never
    /// set: the daemon resolves it once at boot (on when a 0.43.0 user was
    /// already holding the lid, else off) and saves the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lid_closed: Option<bool>,
}

impl KeepAwakeSettings {
    /// The parsed mode. An unknown string (hand-edited file) reads as Off.
    pub fn mode(&self) -> KeepAwakeMode {
        KeepAwakeMode::from_wire(&self.mode).unwrap_or(KeepAwakeMode::Off)
    }
}

fn default_keep_awake_mode() -> String {
    KeepAwakeMode::Off.as_wire().to_string()
}

impl Default for KeepAwakeSettings {
    fn default() -> Self {
        Self { mode: default_keep_awake_mode(), lid_dialog_declined: false, lid_closed: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WakeSchedulerSettings {
    #[serde(default = "default_wake_mode")]
    pub mode: String,
    #[serde(default = "default_wake_interval")]
    pub interval_minutes: u32,
    /// Legacy (pre heartbeat S2) "WakeSystem" checkbox. `WakeSystem` was
    /// never a launchd key and woke nothing. Read only to seed
    /// [`Self::wake_for_heartbeats`] for settings saved before S2.
    #[serde(default)]
    pub wake_system: bool,
    /// Heartbeat S2 (D8): the one switch, "Wake this computer for
    /// heartbeats". `None` = never set since S2; then the old
    /// `mode == "heartbeat" && wake_system` pair decides. Heartbeats fire
    /// whenever the computer is awake either way (D2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_for_heartbeats: Option<bool>,
    /// Heartbeat S2 (D12): also wake while on battery, down to
    /// [`WAKE_BATTERY_FLOOR_PERCENT`]. Off = AC power only.
    #[serde(default)]
    pub wake_on_battery: bool,
}

/// D12 — no scheduled wake on battery below this charge, even with
/// `wake_on_battery` on.
pub const WAKE_BATTERY_FLOOR_PERCENT: u8 = 20;

impl WakeSchedulerSettings {
    /// D8 — is "Wake this computer for heartbeats" on?
    pub fn wake_wanted(&self) -> bool {
        match self.wake_for_heartbeats {
            Some(on) => on,
            None => self.mode == "heartbeat" && self.wake_system,
        }
    }
}

fn default_wake_mode() -> String {
    "on_demand".to_string()
}
fn default_wake_interval() -> u32 {
    1
}

impl Default for WakeSchedulerSettings {
    fn default() -> Self {
        Self {
            mode: default_wake_mode(),
            interval_minutes: default_wake_interval(),
            wake_system: false,
            wake_for_heartbeats: None,
            wake_on_battery: false,
        }
    }
}

/// Style System P3 (prd-style-system-v1 §5/§6) — persisted Style
/// selection. `scheme` is the user's MODE ('dark' | 'light' | 'auto');
/// 'auto' resolution against the OS appearance happens renderer-side.
/// `gaps` is '' for the style's base/compact density or one of the
/// style's declared gap presets (e.g. "regular" / "spacious").
/// The daemon stores these opaquely — validation against the style
/// registry lives in the renderer, which owns `styles.generated.ts`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StyleSettings {
    #[serde(default = "default_style_id")]
    pub id: String,
    #[serde(default = "default_style_palette")]
    pub palette: String,
    #[serde(default = "default_style_scheme")]
    pub scheme: String,
    #[serde(default)]
    pub gaps: String,
}

fn default_style_id() -> String {
    "square".to_string()
}
fn default_style_palette() -> String {
    "charcoal".to_string()
}
fn default_style_scheme() -> String {
    "dark".to_string()
}

impl Default for StyleSettings {
    fn default() -> Self {
        Self {
            id: default_style_id(),
            palette: default_style_palette(),
            scheme: default_style_scheme(),
            gaps: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditorSettings {
    #[serde(default = "default_tab_size")]
    pub tab_size: u32,
    #[serde(default)]
    pub word_wrap: bool,
    #[serde(default)]
    pub show_whitespace: bool,
    #[serde(default = "default_editor_font_size")]
    pub font_size: u32,
    #[serde(default = "default_true")]
    pub indent_guides: bool,
    #[serde(default = "default_true")]
    pub fold_gutter: bool,
    #[serde(default = "default_true")]
    pub autocomplete: bool,
    #[serde(default = "default_true")]
    pub bracket_matching: bool,
    #[serde(default = "default_true")]
    pub line_numbers: bool,
    #[serde(default = "default_true")]
    pub highlight_active_line: bool,
    #[serde(default)]
    pub sticky_scroll: bool,
    #[serde(default)]
    pub minimap: bool,
    #[serde(default = "default_editor_theme")]
    pub theme: String,
    #[serde(default = "default_editor_font_family")]
    pub font_family: String,
    #[serde(default)]
    pub font_ligatures: bool,
    #[serde(default = "default_cursor_style")]
    pub cursor_style: String,
    #[serde(default = "default_true")]
    pub cursor_blink: bool,
    #[serde(default)]
    pub scroll_past_end: bool,
    #[serde(default = "default_true")]
    pub scrollbar_annotations: bool,
    #[serde(default = "default_diff_style")]
    pub diff_style: String,
    #[serde(default)]
    pub format_on_save: bool,
    #[serde(default)]
    pub vim_mode: bool,
}

fn default_tab_size() -> u32 {
    2
}
fn default_editor_font_size() -> u32 {
    13
}
fn default_diff_style() -> String {
    "gutter".to_string()
}
fn default_editor_theme() -> String {
    "k2so-dark".to_string()
}
fn default_editor_font_family() -> String {
    "MesloLGM Nerd Font".to_string()
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            tab_size: 2,
            word_wrap: false,
            show_whitespace: false,
            font_size: 13,
            indent_guides: true,
            fold_gutter: true,
            autocomplete: true,
            bracket_matching: true,
            line_numbers: true,
            highlight_active_line: true,
            sticky_scroll: false,
            minimap: false,
            theme: "k2so-dark".to_string(),
            font_family: "MesloLGM Nerd Font".to_string(),
            font_ligatures: false,
            cursor_style: "bar".to_string(),
            cursor_blink: true,
            scroll_past_end: false,
            scrollbar_annotations: true,
            diff_style: "gutter".to_string(),
            format_on_save: false,
            vim_mode: false,
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            terminal: default_terminal(),
            session_archive_days: default_session_archive_days(),
            keybindings: HashMap::new(),
            project_settings: HashMap::new(),
            focus_groups_enabled: false,
            active_focus_group_id: None,
            sidebar_collapsed: false,
            left_panel_open: true,
            right_panel_open: true,
            left_panel_active_tab: default_left_panel_tab(),
            right_panel_active_tab: default_right_panel_tab(),
            left_panel_tabs: default_left_panel_tabs(),
            right_panel_tabs: default_right_panel_tabs(),
            workspace_layouts: HashMap::new(),
            default_agent: "claude".to_string(),
            default_models: std::collections::BTreeMap::new(),
            timer: TimerSettings::default(),
            agentic_systems_enabled: true,
            keep_daemon_on_quit: true,
            claude_auth_auto_refresh: false,
            last_active_project_id: None,
            last_active_workspace_id: None,
            active_window_hours: default_active_window_hours(),
            owner_display_name: None,
            owner_timezone: None,
            org_chart: false,
            org_chart_night: OrgChartNight::default(),
            allow_remote_instruct: false,
            dns_manage_enabled: false,
            agents_can_create_connections: false,
            federation_enabled: false,
            compute_preview: false,
            usage_single_record: true,
            usage_single_record_default_applied: false,
            usage_antigravity_limits: default_antigravity_limits(),
            usage_antigravity_tokens: false,
            agent_process_names: false,
            ci_preview: false,
            voice_rooms_preview: false,
            home_chat: false,
            home_chat_push: false,
            home_chat_push_previews: true,
            link_previews: true,
            board_file_preview: false,
            k5_cli_beta: default_k5_cli_beta(),
            k5_cli_default_applied: false,
            setup_checklist: false,
            kessel_first_run: false,
            video_rooms_preview: true,
            voice_tunnel_preview: false,
            voice_rooms_count: default_voice_rooms_count(),
            compute_placement: default_compute_placement(),
            permission_cards: true,
            permission_cards_default_applied: false,
            permission_approvers: Vec::new(),
            general_cards: true,
            card_tiers: true,
            card_tiers_default_applied: false,
            card_for_preview: false,
            garden_access: true,
            apps: true,
            apps_process_engine: false,
            apps_auto_prepare: crate::deploy::AUTO_PREPARE_DEFAULT,
            apps_engine_heal: true,
            api_enabled: false,
            postal_enabled: false,
            postal_admins_may_accept: false,
            airgap: false,
            listen_lan: false,
            llm_accounts_storage: String::new(),
            allow_clone_personal_computers: true,
            remote_sessions_enabled: false,
            web_client_enabled: true,
            agent_hooks: true,
            connect_login_ingress: default_connect_login_ingress(),
            connect_db_url: String::new(),
            boot_status_public: None,
            completion_sound_enabled: true,
            completion_sound_volume: default_completion_sound_volume(),
            completion_sound: default_completion_sound(),
            push_gateway_url: None,
            push_gateway_token: None,
            control_host_fallback: false,
            push_message_previews: true,
            push_e2e: default_push_e2e(),
            owner_accounts: Vec::new(),
            owner_color: None,
            owner_display_name_carried: false,
            owner_account_prompt: crate::owner_account_prompt::OwnerAccountPrompt::default(),
            mail_agent_send: default_mail_agent_send(),
            mail_address_cap: default_mail_address_cap(),
            mail_quota_bytes: default_mail_quota_bytes(),
            mail_quota_messages: default_mail_quota_messages(),
            docs_memory_budget_mib: default_docs_memory_budget_mib(),
            docs_save_immediately: false,
            cross_brand_clients: false,
            connect_mfa: false,
            docs_export_wall_secs: 0,
            docs_export_memory_mib: 0,
            docs_export_max_output_mib: 0,
            docs_export_workers: 0,
            multiplayer_cores: std::collections::BTreeMap::new(),
            mail_default_domain: String::new(),
            mail_oauth_gmail_client_id: String::new(),
            mail_oauth_microsoft_client_id: String::new(),
            mail_oauth_microsoft_tenant: String::new(),
            linked_calendars: default_linked_calendars(),
            editor: EditorSettings::default(),
            style: StyleSettings::default(),
            wake_scheduler: WakeSchedulerSettings::default(),
            keep_awake: KeepAwakeSettings::default(),
            tickets: TicketSettings::default(),
            compliance: ComplianceSettings::default(),
        }
    }
}

// ── 0.40.43 (1c) — public /v1 API switch, runtime mirror ─────────────────
//
// Same shape as `federation::SETTING_ENABLED`: the daemon syncs the
// persisted `AppSettings.api_enabled` value into this process at boot and
// after every `/cli/settings/{update,reset}`, so the per-request gate
// (`misc_routes::api_enabled()`) stays a pure, cheap, thread-safe check —
// no per-request disk read — yet the Settings toggle flips the `/v1`
// surface live, with NO daemon restart and no confirm+reboot dialog.

static API_SETTING_ENABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Sync the persisted `api_enabled` setting into this process. The daemon
/// calls this at boot and after a `/cli/settings/update` or `/reset` that
/// (re)establishes the flag's value.
pub fn set_api_enabled(on: bool) {
    API_SETTING_ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The in-process setting alone (no env force), for `test_env`'s per-test
/// snapshot of process switches.
#[cfg(any(test, feature = "test-util"))]
pub(crate) fn api_setting_raw() -> bool {
    API_SETTING_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The runtime mirror of the persisted `api_enabled` setting — one leg of
/// the daemon's `misc_routes::api_enabled()` OR (the other legs are the
/// `K2_API` env flag and the legacy `K2_SANDBOX_API` implication). Reads
/// the atomic only; never touches disk.
pub fn api_enabled_setting() -> bool {
    API_SETTING_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

// ── File I/O ─────────────────────────────────────────────────────────────

fn settings_dir() -> PathBuf {
    crate::paths::k2_home_opt().unwrap_or_else(|| {
        log_debug!("[app_settings] WARNING: no home dir, using current dir");
        crate::paths::home_in_use(".")
    })
}

fn settings_file() -> PathBuf {
    settings_dir().join("settings.json")
}

fn ensure_dir() {
    let dir = settings_dir();
    if !dir.exists() {
        let _ = fs::create_dir_all(&dir);
    }
}

/// Recursive deep-merge of `overlay` into `base`. Matches the behavior
/// of the legacy Tauri `deep_merge` so old settings.json files with
/// partial overlays continue to round-trip identically.
fn deep_merge(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    if let (Some(base_map), Some(overlay_map)) = (base.as_object_mut(), overlay.as_object()) {
        for (key, val) in overlay_map {
            if val.is_object() && base_map.get(key).map_or(false, |v| v.is_object()) {
                let mut base_val = base_map.get(key).unwrap().clone();
                deep_merge(&mut base_val, val);
                base_map.insert(key.clone(), base_val);
            } else {
                base_map.insert(key.clone(), val.clone());
            }
        }
    }
}

#[cfg(unix)]
fn restrict_mode(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = fs::set_permissions(file, fs::Permissions::from_mode(0o600)) {
        log_debug!(
            "[app_settings] WARN: chmod 0o600 on {}: {}",
            file.display(),
            e
        );
    }
}

/// Windows: an owner-only DACL, the 0600 of this OS.
#[cfg(not(unix))]
fn restrict_mode(file: &Path) {
    if let Err(e) = crate::private_fs::make_private_file(file) {
        log_debug!("[app_settings] WARN: make owner-only {}: {}", file.display(), e);
    }
}

#[cfg(unix)]
fn restrict_mode_if_wider(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(file) {
        let mode = meta.permissions().mode() & 0o777;
        if mode != 0o600 {
            if let Err(e) = fs::set_permissions(file, fs::Permissions::from_mode(0o600)) {
                log_debug!(
                    "[app_settings] WARN: tighten mode on {}: {}",
                    file.display(),
                    e
                );
            }
        }
    }
}

#[cfg(not(unix))]
fn restrict_mode_if_wider(file: &Path) {
    let Ok(meta) = fs::metadata(file) else { return };
    if !crate::private_fs::is_private(file, &meta) {
        restrict_mode(file);
    }
}

/// Process-wide lock around `load + merge + save` critical sections.
/// The on-disk file uses tmp+rename so readers never see a torn write,
/// but the lock makes the merge atomic across concurrent
/// `update(partial)` calls inside one process. Sufficient because the
/// daemon is the sole writer now (the Tauri-side proxy hits the daemon
/// over HTTP, so it runs through this same lock).
static SETTINGS_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn settings_lock() -> &'static Mutex<()> {
    SETTINGS_LOCK.get_or_init(|| Mutex::new(()))
}

fn env_truthy(key: &str) -> bool {
    std::env::var(key)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

/// The 0.46.3 one-time migration of the App runtime switch, on a stored
/// settings object (Apps on for real).
///
/// A file without the `apps` key was written by 0.46.2 or older. Those
/// always wrote `appsPreview` (false by default serialization), so a stored
/// false can't be told from "never touched": it reads as unset, and Apps
/// (beta) turn **on**. An owner who had opted into the preview (stored
/// `appsPreview: true`, or `K2_APPS=1` in the daemon's environment at the
/// time) had opted into the unwalled process engine, so that carries over
/// as `appsProcessEngine: true`. The legacy key is always dropped. Once a
/// file has `apps`, this does nothing (the key is the marker), so an
/// owner's later "off" sticks.
pub fn normalize_legacy_apps(obj: &mut serde_json::Map<String, serde_json::Value>, k2_apps_env: bool) -> bool {
    let legacy = obj.remove("appsPreview");
    if obj.contains_key("apps") {
        return legacy.is_some();
    }
    let opted_in = legacy.as_ref().and_then(serde_json::Value::as_bool).unwrap_or(false) || k2_apps_env;
    obj.insert("apps".to_string(), serde_json::Value::Bool(true));
    if opted_in && !obj.contains_key("appsProcessEngine") {
        obj.insert("appsProcessEngine".to_string(), serde_json::Value::Bool(true));
    }
    true
}

/// An incoming partial from an older client may still say `appsPreview`:
/// it means the Apps switch (never the process engine). Mapped to `apps`
/// BEFORE the merge, so the merged object never holds both names; `apps`
/// wins when a caller sends both.
fn normalize_legacy_apps_partial(partial: &mut serde_json::Value) {
    if let Some(obj) = partial.as_object_mut() {
        if let Some(v) = obj.remove("appsPreview") {
            obj.entry("apps".to_string()).or_insert(v);
        }
    }
}

/// Make the [`normalize_legacy_apps`] migration durable: a settings file
/// from 0.46.2 or older is rewritten once with `apps` (and the carried
/// `appsProcessEngine`). Called at daemon boot. `Ok(true)` when it wrote.
pub fn migrate_legacy_apps_switch() -> Result<bool, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let Ok(raw) = fs::read_to_string(&file) else { return Ok(false) };
    let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(&raw) else { return Ok(false) };
    if obj.contains_key("apps") && !obj.contains_key("appsPreview") {
        return Ok(false);
    }
    save(&load())?;
    Ok(true)
}

/// The settings key that records the 0.46.11 permission-cards pass.
pub const PERMISSION_CARDS_DEFAULT_KEY: &str = "permissionCardsDefaultApplied";

/// The wire key of [`AppSettings::permission_approvers`].
pub const PERMISSION_APPROVERS_KEY: &str = "permissionApprovers";

/// At most this many names in [`AppSettings::permission_approvers`].
pub const PERMISSION_APPROVERS_MAX: usize = 20;

/// A `permissionApprovers` value as it is kept: an array of names, each
/// `owner` (the owner token's person) or an enabled Connect login whose role
/// is Owner or Admin; trimmed, lowercased, without repeats. `[]` is
/// everyone who may answer (today's behaviour).
pub fn check_permission_approvers(v: &serde_json::Value) -> Result<Vec<String>, String> {
    let Some(items) = v.as_array() else {
        return Err(format!("{PERMISSION_APPROVERS_KEY} is a list of logins (owners or admins) or \"owner\"; [] is everyone who may answer"));
    };
    if items.len() > PERMISSION_APPROVERS_MAX {
        return Err(format!("{PERMISSION_APPROVERS_KEY} takes at most {PERMISSION_APPROVERS_MAX} names"));
    }
    let users = crate::connect_users::list_users()?;
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let Some(name) = item.as_str().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) else {
            return Err(format!("{PERMISSION_APPROVERS_KEY}: each name is a login's username (got {item})"));
        };
        if name != "owner" {
            let Some(u) = users.iter().find(|u| u.username == name) else {
                return Err(format!("{PERMISSION_APPROVERS_KEY}: there's no login named {name} on this server"));
            };
            if u.disabled {
                return Err(format!("{PERMISSION_APPROVERS_KEY}: {name}'s login is disabled"));
            }
            if !matches!(u.role, crate::connect_users::Role::Owner | crate::connect_users::Role::Admin) {
                return Err(format!("{PERMISSION_APPROVERS_KEY}: {name} is not an owner or admin, so can't answer agents' cards"));
            }
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

/// What [`apply_permission_cards_default`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionCardsDefault {
    /// No settings file (or one `load` can't read): on by the default.
    /// Nothing written.
    NoFile,
    /// The pass ran before, or a person set the switch: nothing touched.
    AlreadyApplied,
    /// It was on already: marked, nothing else changes.
    KeptOn,
    /// It was off and the Access Audit shows a person turned it off:
    /// marked, left off.
    KeptOffByOwner,
    /// Never set (a file from before 0.46.3), or stored off with no sign a
    /// person turned it off (0.46.3 to 0.46.10 wrote `false` on every save,
    /// so a stored false can't be told from "never touched"): turned on,
    /// once. The daemon tells the owner.
    TurnedOn,
}

/// The 0.46.11 one-time move to "permission cards on by default" for a
/// server that already has a settings file. Called at
/// daemon boot, before the setting is synced into the gate.
///
/// Every save from 0.46.3 to 0.46.10 wrote the whole struct, so a stored
/// `permissionCards: false` can't say whether a person turned it off; a
/// missing key is "never set" (a file from before 0.46.3).
/// `owner_turned_off` is the tie-breaker: true when the Access Audit's last
/// server-switch line says a person turned the switch off, and then it
/// stays off. Anything else turns it on, once:
/// [`PERMISSION_CARDS_DEFAULT_KEY`] is written in the same write, and while
/// it is true this does nothing again, so a later off from the owner sticks
/// for good. Every other key in the file is left exactly as it was.
pub fn apply_permission_cards_default(owner_turned_off: &dyn Fn() -> bool) -> Result<PermissionCardsDefault, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(PermissionCardsDefault::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(PermissionCardsDefault::NoFile);
    };
    if obj.get(PERMISSION_CARDS_DEFAULT_KEY) == Some(&serde_json::Value::Bool(true)) {
        return Ok(PermissionCardsDefault::AlreadyApplied);
    }
    let outcome = match obj.get("permissionCards").and_then(serde_json::Value::as_bool) {
        Some(true) => PermissionCardsDefault::KeptOn,
        Some(false) if owner_turned_off() => PermissionCardsDefault::KeptOffByOwner,
        _ => PermissionCardsDefault::TurnedOn,
    };
    obj.insert(
        "permissionCards".to_string(),
        serde_json::Value::Bool(outcome != PermissionCardsDefault::KeptOffByOwner),
    );
    obj.insert(PERMISSION_CARDS_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
        .map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(outcome)
}

/// The settings key that records the 0.46.20 card tiers pass.
pub const CARD_TIERS_DEFAULT_KEY: &str = "cardTiersDefaultApplied";

/// What [`apply_card_tiers_default`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardTiersDefault {
    /// No settings file (or one `load` can't read): on by the default.
    /// Nothing written.
    NoFile,
    /// The pass ran before, or a person set the switch: nothing touched.
    AlreadyApplied,
    /// Stored on already (a person turned the preview on): marked, nothing
    /// else changes.
    KeptOn,
    /// Stored off and the Access Audit shows a person turned it off:
    /// marked, left off.
    KeptOffByOwner,
    /// Never set (every server before 0.46.20), or stored off with no sign
    /// a person turned it off (the preview wrote `false` on every save):
    /// turned on, once. The daemon tells the owner.
    TurnedOn,
    /// The Access Audit (the tie-breaker) couldn't be read: nothing was
    /// written, and the pass runs again at the next boot.
    Deferred,
}

/// The 0.46.20 one-time move to "two kinds of card on by default"
/// (prd-permission-card-tiers-v1 S10) for a server that already has a
/// settings file. Called at daemon boot, before the setting is synced into
/// the gate. The same shape as [`apply_permission_cards_default`]: a stored
/// `cardTiers: false` can't say whether a person chose it (the preview
/// wrote the whole struct on every save), so `owner_turned_off` (the
/// Access Audit's last `cardTiers` line says off) is the tie-breaker.
/// Anything else turns it on, once: [`CARD_TIERS_DEFAULT_KEY`] is written
/// in the same write, and while it is true this does nothing again, so a
/// later off from the owner sticks. Every other key is left as it was.
pub fn apply_card_tiers_default(owner_turned_off: &dyn Fn() -> bool) -> Result<CardTiersDefault, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(CardTiersDefault::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(CardTiersDefault::NoFile);
    };
    if obj.get(CARD_TIERS_DEFAULT_KEY) == Some(&serde_json::Value::Bool(true)) {
        return Ok(CardTiersDefault::AlreadyApplied);
    }
    let outcome = match obj.get("cardTiers").and_then(serde_json::Value::as_bool) {
        Some(true) => CardTiersDefault::KeptOn,
        Some(false) if owner_turned_off() => CardTiersDefault::KeptOffByOwner,
        _ => CardTiersDefault::TurnedOn,
    };
    obj.insert("cardTiers".to_string(), serde_json::Value::Bool(outcome != CardTiersDefault::KeptOffByOwner));
    obj.insert(CARD_TIERS_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(outcome)
}

/// The settings key that records the 0.47.5 one-usage-record pass.
pub const USAGE_SINGLE_RECORD_DEFAULT_KEY: &str = "usageSingleRecordDefaultApplied";

/// What [`apply_usage_single_record_default`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSingleRecordDefault {
    /// No settings file (or one that isn't a JSON object): on by the
    /// default. Nothing written.
    NoFile,
    /// The pass ran before, or a person set the switch: nothing touched.
    AlreadyApplied,
    /// Stored on already (a person turned the preview on): marked.
    KeptOn,
    /// Never set, or stored off: turned on, once. Every save before 0.47.5
    /// wrote `usageSingleRecord: false` (the old default), and no audit
    /// line records a person's choice, so a stored off can't be told from
    /// "never touched".
    TurnedOn,
}

/// The 0.47.5 one-time move to "one usage record per token by default"
/// for a server that already has a settings file. Called at daemon boot,
/// before the setting is synced into the gate. A stored
/// `usageSingleRecord: false` is the old default written by a full save,
/// so it turns on, once; [`USAGE_SINGLE_RECORD_DEFAULT_KEY`] is written in
/// the same write, and while it is true this does nothing again, so a
/// later off from the owner sticks. Every other key is left as it was.
pub fn apply_usage_single_record_default() -> Result<UsageSingleRecordDefault, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(UsageSingleRecordDefault::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(UsageSingleRecordDefault::NoFile);
    };
    if obj.get(USAGE_SINGLE_RECORD_DEFAULT_KEY) == Some(&serde_json::Value::Bool(true)) {
        return Ok(UsageSingleRecordDefault::AlreadyApplied);
    }
    let outcome = match obj.get("usageSingleRecord").and_then(serde_json::Value::as_bool) {
        Some(true) => UsageSingleRecordDefault::KeptOn,
        _ => UsageSingleRecordDefault::TurnedOn,
    };
    obj.insert("usageSingleRecord".to_string(), serde_json::Value::Bool(true));
    obj.insert(USAGE_SINGLE_RECORD_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(outcome)
}

/// The settings key that records the 0.47.0 "k5 on by default" pass.
pub const K5_CLI_DEFAULT_KEY: &str = "k5CliDefaultApplied";

/// What [`apply_k5_cli_default`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum K5CliDefault {
    /// Not a build where the k5 program is the default (brand k2): nothing
    /// read, nothing written.
    NotThisBuild,
    /// No settings file (or one that isn't a JSON object): the default
    /// (on) is what every reader sees. Nothing written.
    NoFile,
    /// The pass ran before: nothing touched.
    AlreadyApplied,
    /// It was on already: marked, nothing else changes.
    KeptOn,
    /// Stored off and the Access Audit's last `k5_cli.switch` line says a
    /// person turned it off (in K2 or here): marked, left off.
    KeptOffByOwner,
    /// Stored off with no person's off on record (K2 wrote `false` on
    /// every save, so a stored false can't be told from "never touched"),
    /// or never set: turned on, once.
    TurnedOn,
    /// The Access Audit (the tie-breaker) couldn't be read: nothing was
    /// written, and the pass runs again at the next boot.
    Deferred,
}

/// The 0.47.0 one-time move to "the k5 program by default"
/// for a settings file that already exists: the one K2 wrote, which the
/// home move brings along, says `k5CliBeta: false` whether or not anyone
/// chose it. Called at daemon boot, before the commands are linked.
///
/// Brand k2 ([`K5_CLI_BETA_DEFAULT`] off): [`K5CliDefault::NotThisBuild`],
/// nothing read. Otherwise the shape of [`apply_card_tiers_default`]:
/// `owner_turned_off` (`Some(true)`: the Access Audit's last
/// `k5_cli.switch` line says off; `None`: the audit can't be read) is the
/// tie-breaker, anything else turns it on, once, and
/// [`K5_CLI_DEFAULT_KEY`] is written in the same write, so a later switch
/// back to the script sticks. Every other key is left as it was.
pub fn apply_k5_cli_default(owner_turned_off: &dyn Fn() -> Option<bool>) -> Result<K5CliDefault, String> {
    apply_k5_cli_default_in(K5_CLI_BETA_DEFAULT, owner_turned_off)
}

/// [`apply_k5_cli_default`] with the build's default given (`on_by_default`),
/// so either brand's pass is proved in any build.
pub fn apply_k5_cli_default_in(on_by_default: bool, owner_turned_off: &dyn Fn() -> Option<bool>) -> Result<K5CliDefault, String> {
    if !on_by_default {
        return Ok(K5CliDefault::NotThisBuild);
    }
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(K5CliDefault::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(K5CliDefault::NoFile);
    };
    if obj.get(K5_CLI_DEFAULT_KEY) == Some(&serde_json::Value::Bool(true)) {
        return Ok(K5CliDefault::AlreadyApplied);
    }
    let outcome = match obj.get("k5CliBeta").and_then(serde_json::Value::as_bool) {
        Some(true) => K5CliDefault::KeptOn,
        Some(false) => match owner_turned_off() {
            None => return Ok(K5CliDefault::Deferred),
            Some(true) => K5CliDefault::KeptOffByOwner,
            Some(false) => K5CliDefault::TurnedOn,
        },
        None => K5CliDefault::TurnedOn,
    };
    obj.insert("k5CliBeta".to_string(), serde_json::Value::Bool(outcome != K5CliDefault::KeptOffByOwner));
    obj.insert(K5_CLI_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(outcome)
}

/// What [`apply_new_server_defaults`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewServerDefaults {
    /// A settings file is already there (or can't be checked): nothing
    /// touched, whatever it says or leaves out.
    HasFile,
    /// No settings file, but the database shows a server already in use:
    /// nothing written, so both stay off.
    InUse,
    /// A brand-new server: a settings file was written with both on.
    TurnedOn,
}

/// 0.46.11 (through K2): the Get started list (`setupChecklist`)
/// and Kessel at first run (`kesselFirstRun`) start on for a brand-new
/// server only. Called once per daemon boot, right after the database
/// opens. The serde defaults stay off, so a settings file that leaves the
/// keys out still reads them as off, and an updating server keeps them off.
///
/// "No settings file" alone doesn't mean a new server: a server in use
/// may never have saved one. So the signal is both:
/// - no settings file yet, and
/// - `server_in_use` false. The daemon passes
///   `first_run::server_in_use`, migration 0290's rule (no existing-install
///   cutoff, no project but the audit sentinels, no LLM account), which
///   the setup checklist already uses to tell an existing install.
///
/// Then it writes the file once, with both keys on (and
/// [`PERMISSION_CARDS_DEFAULT_KEY`], since a new server's permission cards
/// are already on by default, so that pass leaves the file alone on the
/// next boot). From then on the file exists and this does nothing again,
/// so a later off from the owner stays off. [`load`] stays read-only.
pub fn apply_new_server_defaults(server_in_use: &dyn Fn() -> bool) -> Result<NewServerDefaults, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    match fs::symlink_metadata(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Ok(NewServerDefaults::HasFile),
    }
    if server_in_use() {
        return Ok(NewServerDefaults::InUse);
    }
    let settings = AppSettings {
        setup_checklist: true,
        kessel_first_run: true,
        permission_cards_default_applied: true,
        card_tiers_default_applied: true,
        usage_single_record_default_applied: true,
        // Its k5CliBeta is the default already (on in brand k5), so the
        // k5 pass leaves the file alone on the next boot.
        k5_cli_default_applied: K5_CLI_BETA_DEFAULT,
        ..AppSettings::default()
    };
    let json = serde_json::to_string_pretty(&settings).map_err(|e| format!("serialize settings: {e}"))?;
    ensure_dir();
    write_settings_file(&json)?;
    Ok(NewServerDefaults::TurnedOn)
}

/// The refusal for `gardenAccess: false` (or anything but `true`).
pub const GARDEN_ACCESS_ALWAYS_ON: &str =
    concat!("gardenAccess can't be turned off: Garden access is how Gardens work from 0.46.3 (see `", cli_name!(), " study garden-changes`)");

/// The Org Chart's night times (`orgChartNight`), `HH:MM` in the owner's
/// timezone. Checked by `org_chart::day::NightTimes::parse` on write.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OrgChartNight {
    /// Heads are woken to write their bulletins.
    #[serde(default = "default_org_run_at")]
    pub run_at: String,
    /// One more line to a head that hasn't written yet.
    #[serde(default = "default_org_last_call_at")]
    pub last_call_at: String,
    /// The read marker's new day starts (the bulletin pops up again). The
    /// PRD's `editionAt` is read as this (answer 7: no editions).
    #[serde(default = "default_org_day_starts_at", alias = "editionAt")]
    pub day_starts_at: String,
}

fn default_org_run_at() -> String {
    "01:00".to_string()
}
fn default_org_last_call_at() -> String {
    "04:30".to_string()
}
fn default_org_day_starts_at() -> String {
    "06:00".to_string()
}

impl Default for OrgChartNight {
    fn default() -> Self {
        OrgChartNight {
            run_at: default_org_run_at(),
            last_call_at: default_org_last_call_at(),
            day_starts_at: default_org_day_starts_at(),
        }
    }
}

/// Read `~/.k2/settings.json` and parse into `AppSettings`. Missing
/// or malformed files yield `AppSettings::default()`. Always
/// deep-merges with defaults so freshly-added keys are present in
/// returned values.
///
/// Legacy "projects" key is migrated in-memory to "projectSettings"
/// matching the pre-Unit-7a Tauri reader.
pub fn load() -> AppSettings {
    ensure_dir();
    let file = settings_file();
    if !file.exists() {
        return AppSettings::default();
    }
    restrict_mode_if_wider(&file);
    let raw = match fs::read_to_string(&file) {
        Ok(s) => s,
        Err(_) => return AppSettings::default(),
    };
    let mut parsed: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => return AppSettings::default(),
    };
    if let Some(obj) = parsed.as_object_mut() {
        if obj.contains_key("projects") && !obj.contains_key("projectSettings") {
            if let Some(v) = obj.remove("projects") {
                obj.insert("projectSettings".to_string(), v);
            }
        }
        normalize_legacy_apps(obj, env_truthy("K2_APPS"));
        // 0.46.3: Garden access is always on; an older file's `false`
        // (the retired switch) no longer counts.
        obj.remove("gardenAccess");
    }
    let mut defaults = serde_json::to_value(AppSettings::default()).unwrap_or_default();
    deep_merge(&mut defaults, &parsed);
    serde_json::from_value(defaults).unwrap_or_default()
}

/// Write `settings` to `~/.k2so/settings.json` via tmp+rename so a
/// concurrent reader never sees a partial file. Restricts the result
/// to mode 0o600 because the payload holds tokens (for example the
/// push gateway token).
pub fn save(settings: &AppSettings) -> Result<(), String> {
    ensure_dir();
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    // Sew S27: `ownerAccounts` picks the `k2:owner` chat profile's name.
    crate::tool_hook::kick_reconcile();
    Ok(())
}

/// The tmp+rename write behind [`save`], mode 0o600.
fn write_settings_file(json: &str) -> Result<(), String> {
    let file = settings_file();
    let tmp = file.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("write {tmp:?}: {e}"))?;
    fs::rename(&tmp, &file).map_err(|e| format!("rename {tmp:?} -> {file:?}: {e}"))?;
    restrict_mode(&file);
    Ok(())
}

/// One-time scrub for the removed ngrok Companion server. Its settings
/// lived in a top-level `companion` block that can still hold a live
/// ngrok auth token and an old argon2 password hash. Nothing reads the
/// block any more, so drop it from settings.json and leave every other
/// key's value as it was. Called at daemon boot; a file without the key
/// (or with no file, or a file that isn't a JSON object) is not touched.
/// `Ok(true)` when it wrote.
pub fn scrub_legacy_companion_block() -> Result<bool, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    if obj.remove("companion").is_none() {
        return Ok(false);
    }
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
        .map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(true)
}

/// Atomic load + deep-merge `partial` + save. Returns the post-merge
/// `AppSettings` so callers can echo it back to the renderer in one
/// round-trip.
/// The new k5 command switch (`k5CliBeta`) as the commands' heal reads it:
/// through `k2_client::app_settings_view`, the read the desktop app makes
/// too, so the daemon and the app never link the commands at different
/// targets (the view and [`load`] differ only for a file with a wrong type
/// on some other field).
pub fn k5_cli_beta() -> bool {
    k2_client::app_settings_view::load().k5_cli_beta
}

/// Keys `/cli/settings/update` refuses outright: the K5 Admin Agent server
/// switch lives in its own table (`crate::admin_agent`), never in settings.
pub const ADMIN_AGENTS_KEYS: &[&str] = &["adminAgents", "admin_agents"];

pub fn update(mut partial: serde_json::Value) -> Result<AppSettings, String> {
    let _guard = settings_lock().lock();
    // The K5 Admin Agent server switch (prd-k5-admin-agent-v3 C-10.1) is
    // not a setting: only its own owner-checked route writes it. Refused
    // both ways, before anything is read or written.
    if let Some(key) = ADMIN_AGENTS_KEYS.iter().find(|k| partial.get(**k).is_some()) {
        return Err(format!("{key} isn't a setting here: the server's owner turns it on or off with its own command, with this computer's owner check"));
    }
    normalize_legacy_apps_partial(&mut partial);
    // 0.46.1: the read path forgives a bad completion-sound value (it
    // falls back to the default); a WRITE of one is refused loudly so a
    // caller never gets a silent "ok" for a value that was not kept.
    if let Some(v) = partial.get("completionSoundVolume") {
        if completion_sound_volume_from(v).is_none() {
            return Err(format!("completionSoundVolume must be a number 0-100 (got {v})"));
        }
    }
    if let Some(v) = partial.get("pushE2E") {
        if v.as_str().and_then(crate::push::e2e::PushE2eMode::from_wire).is_none() {
            return Err(format!(
                "pushE2E must be one of {} (got {v})",
                crate::push::e2e::PUSH_E2E_MODES.join("|")
            ));
        }
    }
    // 0.46.16: who agents' cards go to; stored checked and normalized.
    if let Some(v) = partial.get_mut(PERMISSION_APPROVERS_KEY) {
        *v = serde_json::json!(check_permission_approvers(v)?);
    }
    // 0.46.3: Garden access has no off switch.
    if let Some(v) = partial.get("gardenAccess") {
        if v != &serde_json::Value::Bool(true) {
            return Err(GARDEN_ACCESS_ALWAYS_ON.to_string());
        }
    }
    // Settings → Cores → Multiplayer: known core ids, booleans only.
    if let Some(v) = partial.get(crate::docs_cores::SETTING_KEY) {
        crate::docs_cores::validate_partial(v)?;
    }
    if let Some(v) = partial.get("completionSound") {
        if !v.as_str().is_some_and(|name| COMPLETION_SOUNDS.contains(&name)) {
            return Err(format!(
                "completionSound must be one of {} (got {v})",
                COMPLETION_SOUNDS.join("|")
            ));
        }
    }
    // 0.46.6: the account server address. Empty clears it (back to the
    // built-in server); anything else must pass `connect_db::normalize`
    // and is stored normalized.
    if let Some(v) = partial.get_mut(crate::connect_db::SETTING_KEY) {
        let raw = v
            .as_str()
            .ok_or_else(|| format!("{} must be a string (got {v})", crate::connect_db::SETTING_KEY))?;
        let stored = if raw.trim().is_empty() { String::new() } else { crate::connect_db::normalize(raw)? };
        *v = serde_json::Value::String(stored);
    }
    // 0.46.13: the server's default model per harness.
    if let Some(v) = partial.get_mut(DEFAULT_MODELS_KEY) {
        validate_default_models(v)?;
    }
    // 0.46.11: a person who sets the permission-cards switch has chosen;
    // the one-time default pass never touches it again.
    if partial.get("permissionCards").is_some() {
        if let Some(obj) = partial.as_object_mut() {
            obj.insert(PERMISSION_CARDS_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
        }
    }
    // 0.46.20: the same for the card tiers switch.
    if partial.get("cardTiers").is_some() {
        if let Some(obj) = partial.as_object_mut() {
            obj.insert(CARD_TIERS_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
        }
    }
    // 0.47.5: the same for the one-usage-record switch.
    if partial.get("usageSingleRecord").is_some() {
        if let Some(obj) = partial.as_object_mut() {
            obj.insert(USAGE_SINGLE_RECORD_DEFAULT_KEY.to_string(), serde_json::Value::Bool(true));
        }
    }
    let current = load();
    let mut current_val = serde_json::to_value(&current)
        .map_err(|e| format!("serialize current settings: {e}"))?;
    deep_merge(&mut current_val, &partial);
    let merged: AppSettings = serde_json::from_value(current_val)
        .map_err(|e| format!("deserialize merged settings: {e}"))?;
    // S1: reject an unknown mode LOUDLY rather than persist a string the
    // reader would silently fail-closed on.
    if ConnectLoginIngress::from_wire(&merged.connect_login_ingress).is_none() {
        return Err(format!(
            "connectLoginIngress must be one of edge|any|off (got {:?})",
            merged.connect_login_ingress
        ));
    }
    if let Some(mode) = merged.boot_status_public.as_deref() {
        if BootStatusPublic::from_wire(mode).is_none() {
            return Err(format!("bootStatusPublic must be one of compat|ghost (got {mode:?})"));
        }
    }
    if crate::compute::PlacementPolicy::from_wire(&merged.compute_placement).is_none() {
        return Err(format!("computePlacement must be one of v1|v2 (got {:?})", merged.compute_placement));
    }
    if merged.voice_rooms_count > crate::voice_rooms::ROOMS_MAX {
        return Err(format!(
            "voiceRoomsCount must be 0-{} (got {})",
            crate::voice_rooms::ROOMS_MAX,
            merged.voice_rooms_count
        ));
    }
    if KeepAwakeMode::from_wire(&merged.keep_awake.mode).is_none() {
        return Err(format!(
            "keepAwake.mode must be one of off|working|always (got {:?})",
            merged.keep_awake.mode
        ));
    }
    for (key, value) in [
        ("tickets.briefPolicy", &merged.tickets.brief_policy),
        ("tickets.assigneePolicy", &merged.tickets.assignee_policy),
    ] {
        if crate::feedback_brief::TicketRule::from_wire(value).is_none() {
            return Err(format!("{key} must be one of off|warn|require (got {value:?})"));
        }
    }

    for (key, value, (lo, hi)) in [
        ("compliance.retentionDays", merged.compliance.retention_days, COMPLIANCE_RETENTION_DAYS_RANGE),
        ("compliance.osPatchDays", merged.compliance.os_patch_days, COMPLIANCE_OS_PATCH_DAYS_RANGE),
    ] {
        if !(lo..=hi).contains(&value) {
            return Err(format!("{key} must be {lo}-{hi} (got {value})"));
        }
    }

    let mut merged = merged;
    merged.default_models.retain(|_, m| !m.trim().is_empty());
    save(&merged)?;
    Ok(merged)
}

/// Wire name of [`AppSettings::default_models`].
pub const DEFAULT_MODELS_KEY: &str = "defaultModels";

/// The harnesses a server default model can be set for: the CLIs K2 knows
/// a model flag for ([`crate::workspace::model_splice`]).
pub const DEFAULT_MODEL_HARNESSES: &[&str] = &["claude", "codex", "grok", "gemini", "cursor-agent", "pi"];

/// A model id K2 will put on a command line or type after `/model`: one
/// token of letters, digits and `. _ - : / @ [ ]` (`opus`,
/// `claude-opus-5-5`, `sonnet[1m]`, `gpt-5.3-codex`), at most 128
/// characters, never starting with `-`.
pub fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-:/@[]".contains(c))
}

/// Check (and trim) a `defaultModels` write: an object of known harness →
/// model id, where "" (or null) clears that harness.
fn validate_default_models(v: &mut serde_json::Value) -> Result<(), String> {
    let Some(obj) = v.as_object_mut() else {
        return Err(format!("{DEFAULT_MODELS_KEY} must be an object of harness → model id (got {v})"));
    };
    for (harness, model) in obj.iter_mut() {
        if !DEFAULT_MODEL_HARNESSES.contains(&harness.as_str()) {
            return Err(format!(
                "{DEFAULT_MODELS_KEY}: unknown harness {harness:?} (one of {})",
                DEFAULT_MODEL_HARNESSES.join("|")
            ));
        }
        let id = match model {
            serde_json::Value::Null => String::new(),
            serde_json::Value::String(s) => s.trim().to_string(),
            other => return Err(format!("{DEFAULT_MODELS_KEY}.{harness} must be a model id (got {other})")),
        };
        if !id.is_empty() && !valid_model_id(&id) {
            return Err(format!("{DEFAULT_MODELS_KEY}.{harness}: {id:?} is not a model id"));
        }
        *model = serde_json::Value::String(id);
    }
    Ok(())
}

/// The `defaultModels` key for a CLI binary name, when it has one
/// (Cursor's `agent` binary is `cursor-agent`).
pub fn default_model_harness(bin: &str) -> Option<&'static str> {
    let bin = if bin == "agent" { "cursor-agent" } else { bin };
    DEFAULT_MODEL_HARNESSES.iter().copied().find(|h| *h == bin)
}

/// The server's default model for the CLI `command` runs (its first token,
/// path and `.exe` stripped), or `None`.
pub fn server_default_model(command: &str) -> Option<String> {
    let harness = default_model_harness(crate::workspace::model_splice::binary_token(command))?;
    load().default_models.get(harness).map(|m| m.trim().to_string()).filter(|m| !m.is_empty())
}

/// Restore defaults: write `AppSettings::default()` over the on-disk
/// file and delete the old Companion password hash from the macOS
/// Keychain if an older install left one there.
///
/// `compliance` is kept as it is (SOC 2 report card, Steward F-2): only the
/// Owner's own route (`/cli/compliance/settings`) changes it, and with the
/// owner token only after this computer's own user check.
pub fn reset() -> Result<AppSettings, String> {
    let _guard = settings_lock().lock();
    let mut defaults = AppSettings::default();
    defaults.compliance = load().compliance;
    save(&defaults)?;

    // Best-effort Keychain delete. The helper swallows its own errors
    // (non-macOS dev / no `security` CLI) — a missing Keychain entry
    // also won't fail the reset, which matches the legacy Tauri
    // behavior.
    crate::companion::keychain::delete_password_hash();

    Ok(defaults)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each test points HOME at a fresh tempdir so `~/.k2/settings.json`
    /// is isolated from the developer's real settings file and from
    /// concurrent tests.
    /// Holds a `crate::test_env::TempHome` (the ONE env lock; HOME
    /// restored and the dir removed on drop, also on panic).
    struct HomeGuard {
        _home: crate::test_env::TempHome,
    }

    impl HomeGuard {
        fn new() -> Self {
            Self {
                _home: crate::test_env::TempHome::new(),
            }
        }
    }

    // Re-use the crate-wide HOME_LOCK from `themes` (now a handle to the
    // ONE env lock, `crate::test_env::lock()`) so the HOME-mutating
    // tests across modules (themes, skill_layers, chat_history, app_settings,
    // whats_new) all serialize on a single mutex. Cargo's parallel runner
    // would otherwise race separate per-module locks against each other
    // — they each guard their own module's tests but nothing stops two
    // modules from mutating `$HOME` simultaneously. Phase 2 Unit 6's
    // 68-test backfill (commit b65a5195) widened that pre-existing race
    // and broke `whats_new::tests::read_write_clear_state_roundtrips`
    // reliably; centralizing on one lock closes it.
    use crate::themes::HOME_LOCK as TEST_LOCK;

    /// The thin client reads three fields through
    /// `k2_client::app_settings_view` instead of linking this module. Pin
    /// that view to `load()` for every file shape the view claims to match
    /// (missing, empty, garbage, set values, partial wake block, a wrong
    /// type on a viewed field).
    #[test]
    fn client_settings_view_matches_load() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let file = settings_file();
        std::fs::create_dir_all(file.parent().expect("settings dir")).expect("mkdir ~/.k2");
        let cases: [Option<&str>; 9] = [
            None,
            Some("{}"),
            Some("not json"),
            Some(r#"{"keepDaemonOnQuit": false, "airgap": true, "wakeScheduler": {"mode": "heartbeat", "intervalMinutes": 15, "wakeSystem": true}}"#),
            Some(r#"{"wakeScheduler": {"intervalMinutes": 7}}"#),
            Some(r#"{"keepDaemonOnQuit": "no", "airgap": true}"#),
            Some(r#"{"keepDaemonOnQuit": null}"#),
            Some(r#"{"k5CliBeta": true}"#),
            Some(r#"{"k5CliBeta": "yes"}"#),
        ];
        for raw in cases {
            match raw {
                Some(r) => std::fs::write(&file, r).expect("write settings.json"),
                None => {
                    if file.exists() {
                        std::fs::remove_file(&file).expect("remove settings.json");
                    }
                }
            }
            assert_eq!(k2_client::app_settings_view::settings_file(), file, "same file");
            let full = load();
            let view = k2_client::app_settings_view::load();
            assert_eq!(view.keep_daemon_on_quit, full.keep_daemon_on_quit, "keepDaemonOnQuit for {raw:?}");
            assert_eq!(view.airgap, full.airgap, "airgap for {raw:?}");
            assert_eq!(view.wake_scheduler.mode, full.wake_scheduler.mode, "wake mode for {raw:?}");
            assert_eq!(
                view.wake_scheduler.interval_minutes, full.wake_scheduler.interval_minutes,
                "wake interval for {raw:?}"
            );
            assert_eq!(view.wake_scheduler.wake_system, full.wake_scheduler.wake_system, "wakeSystem for {raw:?}");
            assert_eq!(view.k5_cli_beta, full.k5_cli_beta, "k5CliBeta for {raw:?}");
        }
    }

    /// Kessel at first run (prd-setup-checklist-v1 §10): off by default, wire
    /// name `kesselFirstRun`, and an old file without it reads as off.
    #[test]
    fn kessel_first_run_is_off_by_default_under_its_wire_name() {
        assert!(!AppSettings::default().kessel_first_run);
        let mut v = serde_json::to_value(AppSettings::default()).expect("json");
        assert_eq!(v["kesselFirstRun"], serde_json::json!(false), "wire name");
        v["kesselFirstRun"] = serde_json::json!(true);
        let on: AppSettings = serde_json::from_value(v.clone()).expect("parse");
        assert!(on.kessel_first_run);
        v.as_object_mut().expect("object").remove("kesselFirstRun");
        let old: AppSettings = serde_json::from_value(v).expect("parse");
        assert!(!old.kessel_first_run, "missing reads as off");
    }

    /// New k5 command (Beta): the brand's default (off in brand k2, on in
    /// brand k5), wire name `k5CliBeta`, and an old file without it reads
    /// the default. The pass's mark is written only where the default is
    /// on: brand k2's file never holds `k5CliDefaultApplied`.
    #[test]
    fn k5_cli_beta_is_the_brands_default_under_its_wire_name() {
        assert_eq!(AppSettings::default().k5_cli_beta, K5_CLI_BETA_DEFAULT);
        assert_eq!(K5_CLI_BETA_DEFAULT, crate::brand::BRAND_ID == "k5", "on by default in brand k5 alone");
        let mut v = serde_json::to_value(AppSettings::default()).expect("json");
        assert_eq!(v["k5CliBeta"], serde_json::json!(K5_CLI_BETA_DEFAULT), "wire name");
        assert_eq!(
            v.get(K5_CLI_DEFAULT_KEY).is_some(),
            K5_CLI_BETA_DEFAULT,
            "the pass's mark is in the file only where the k5 program is the default"
        );
        v["k5CliBeta"] = serde_json::json!(!K5_CLI_BETA_DEFAULT);
        let flipped: AppSettings = serde_json::from_value(v.clone()).expect("parse");
        assert_eq!(flipped.k5_cli_beta, !K5_CLI_BETA_DEFAULT, "what the file says is kept");
        v.as_object_mut().expect("object").remove("k5CliBeta");
        let old: AppSettings = serde_json::from_value(v).expect("parse");
        assert_eq!(old.k5_cli_beta, K5_CLI_BETA_DEFAULT, "missing reads the default");
    }

    /// The 0.47.0 pass in a build where the k5 program is the default
    /// (brand k5's, proved here in any build): K2's file (`k5CliBeta:
    /// false` on every save) turns on once; a person's off on record stays
    /// off; an on stays on; a file without the key turns on; each is
    /// marked, and the next pass touches nothing, so a later switch back
    /// to the script sticks. An unreadable audit writes nothing. In a build
    /// where it's off by default (brand k2) nothing is read or written.
    #[test]
    fn the_k5_cli_default_pass_turns_k2s_off_on_once() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let no_off = || Some(false);
        let owner_off = || Some(true);
        let unreadable = || None;
        let never = || -> Option<bool> { panic!("the audit is read only for a stored off") };

        // Brand k2's build: nothing read, nothing written.
        fs::write(settings_file(), r#"{"k5CliBeta": false}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(false, &never).expect("k2"), K5CliDefault::NotThisBuild);
        assert_eq!(fs::read_to_string(settings_file()).expect("read"), r#"{"k5CliBeta": false}"#, "brand k2: untouched");

        // No file: the default is what readers see; nothing written.
        fs::remove_file(settings_file()).expect("rm");
        assert_eq!(apply_k5_cli_default_in(true, &never).expect("no file"), K5CliDefault::NoFile);
        assert!(!settings_file().exists());

        // K2's file: stored off, no person's off on record: on, marked, once.
        fs::write(settings_file(), r#"{"defaultAgent": "codex", "k5CliBeta": false, "permissionCards": true}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &no_off).expect("k2 file"), K5CliDefault::TurnedOn);
        let v = stored_json();
        assert_eq!((v["k5CliBeta"].as_bool(), v[K5_CLI_DEFAULT_KEY].as_bool()), (Some(true), Some(true)), "{v}");
        assert_eq!((v["defaultAgent"].as_str(), v["permissionCards"].as_bool()), (Some("codex"), Some(true)), "other keys kept: {v}");
        // The owner switches back to the script: the next boot keeps it.
        fs::write(settings_file(), r#"{"k5CliBeta": false, "k5CliDefaultApplied": true}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &never).expect("again"), K5CliDefault::AlreadyApplied);
        assert_eq!(stored_json()["k5CliBeta"], serde_json::json!(false), "the owner's off sticks");

        // A person's off on record (in K2): kept off, marked.
        fs::write(settings_file(), r#"{"k5CliBeta": false}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &owner_off).expect("owner off"), K5CliDefault::KeptOffByOwner);
        let v = stored_json();
        assert_eq!((v["k5CliBeta"].as_bool(), v[K5_CLI_DEFAULT_KEY].as_bool()), (Some(false), Some(true)), "{v}");

        // On already (an owner who tried the Beta in K2): kept, marked.
        fs::write(settings_file(), r#"{"k5CliBeta": true}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &never).expect("on"), K5CliDefault::KeptOn);
        assert_eq!(stored_json()[K5_CLI_DEFAULT_KEY], serde_json::json!(true));

        // Never set (a file from before the switch): on.
        fs::write(settings_file(), r#"{"defaultAgent": "claude"}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &never).expect("missing"), K5CliDefault::TurnedOn);
        assert_eq!(stored_json()["k5CliBeta"], serde_json::json!(true));

        // The audit can't be read: nothing written, the next boot tries again.
        fs::write(settings_file(), r#"{"k5CliBeta": false}"#).expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &unreadable).expect("deferred"), K5CliDefault::Deferred);
        assert_eq!(fs::read_to_string(settings_file()).expect("read"), r#"{"k5CliBeta": false}"#, "nothing written");

        // Not a JSON object: the readers' defaults; nothing written.
        fs::write(settings_file(), "not json").expect("write");
        assert_eq!(apply_k5_cli_default_in(true, &never).expect("garbage"), K5CliDefault::NoFile);
        assert_eq!(fs::read_to_string(settings_file()).expect("read"), "not json");

        // This build's own pass is the brand's.
        fs::write(settings_file(), r#"{"k5CliBeta": false}"#).expect("write");
        let want = if K5_CLI_BETA_DEFAULT { K5CliDefault::TurnedOn } else { K5CliDefault::NotThisBuild };
        assert_eq!(apply_k5_cli_default(&no_off).expect("this build"), want);
    }

    /// New k5 command (Beta) keeps the brand's default (off in brand k2, on
    /// in brand k5) on a first install and on an update. A fresh server
    /// reads the default, and the settings file its first boot writes says
    /// it. A file from an older release (no `k5CliBeta`) reads the default
    /// after every boot pass the daemon runs on it, in the daemon's order,
    /// and after an ordinary settings write. An owner's choice the other
    /// way is kept the same way: only the owner's `/cli/k5-cli` route
    /// changes it.
    #[test]
    fn k5_cli_beta_keeps_the_brands_default_on_first_install_and_on_update() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::remove("K2_APPS");
        let d = K5_CLI_BETA_DEFAULT;
        let off_now = |when: &str| {
            assert_eq!(load().k5_cli_beta, d, "load reads the default {when}");
            assert_eq!(k5_cli_beta(), d, "the commands' heal reads the default {when}");
        };
        // The daemon's boot passes over an existing file, in its order.
        let boot = |when: &str| {
            apply_permission_cards_default(&no_off_on_record).expect("permission cards pass");
            migrate_legacy_apps_switch().expect("apps pass");
            assert_eq!(apply_new_server_defaults(&not_in_use).expect("new server pass"), NewServerDefaults::HasFile, "{when}");
            scrub_legacy_companion_block().expect("companion scrub");
            assert_ne!(apply_k5_cli_default(&|| Some(false)).expect("k5 pass"), K5CliDefault::Deferred, "{when}");
        };

        // First install: no file, then the first boot writes one.
        assert!(!settings_file().exists());
        off_now("with no settings file");
        assert_eq!(apply_new_server_defaults(&not_in_use).expect("first boot"), NewServerDefaults::TurnedOn);
        assert_eq!(stored_json()["k5CliBeta"], serde_json::json!(d), "the first boot writes the default");
        off_now("after the first boot");
        boot("the second boot");
        off_now("after the second boot");

        // Update: files from older releases, none with the key.
        let old_files = [
            "{}",
            r#"{"defaultAgent": "codex"}"#,
            r#"{"appsPreview": true, "permissionCards": false}"#,
            r#"{"apps": true, "permissionCards": true, "permissionCardsDefaultApplied": true}"#,
            r#"{"companion": {"enabled": true}, "setupChecklist": true}"#,
        ];
        for raw in old_files {
            fs::write(settings_file(), raw).expect("write settings.json");
            off_now(&format!("before the boot, for {raw}"));
            boot(raw);
            off_now(&format!("after the boot, for {raw}"));
            assert_ne!(stored_json().get("k5CliBeta"), Some(&serde_json::json!(!d)), "never stored the other way, for {raw}");
            update(serde_json::json!({"defaultAgent": "claude"})).expect("an ordinary write");
            assert_eq!(stored_json()["k5CliBeta"], serde_json::json!(d), "a write stores the default, for {raw}");
            off_now(&format!("after a write, for {raw}"));
        }

        // An owner who chose the other way keeps it through the same
        // passes (in brand k5 the pass has run: its mark is there).
        let other = if d {
            r#"{"appsPreview": true, "companion": {}, "k5CliBeta": false, "k5CliDefaultApplied": true}"#
        } else {
            r#"{"appsPreview": true, "companion": {}, "k5CliBeta": true}"#
        };
        fs::write(settings_file(), other).expect("write settings.json");
        boot("an owner's choice");
        update(serde_json::json!({"defaultAgent": "claude"})).expect("an ordinary write");
        assert!(load().k5_cli_beta != d && k5_cli_beta() != d, "the owner's choice is kept");
    }

    #[test]
    fn load_returns_defaults_when_file_missing() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let s = load();
        assert_eq!(s.default_agent, "claude");
        assert_eq!(s.terminal.font_size, 13);
        assert_eq!(s.editor.font_size, 13);
    }

    #[test]
    fn save_then_load_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let mut s = AppSettings::default();
        s.default_agent = "codex".into();
        s.terminal.font_size = 15;
        save(&s).expect("save");
        let loaded = load();
        assert_eq!(loaded.default_agent, "codex");
        assert_eq!(loaded.terminal.font_size, 15);
    }

    /// Garden access has no off switch (0.46.3): a new
    /// install reads true, a file that stored the retired `false` reads
    /// true, and a write of `false` is refused with nothing written.
    #[test]
    fn garden_access_is_always_on_and_cannot_be_written_off() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(load().garden_access, "new install: on");
        ensure_dir();
        fs::write(settings_file(), r#"{"gardenAccess": false, "defaultAgent": "codex"}"#).expect("old file");
        let s = load();
        assert!(s.garden_access, "an older file's false no longer counts");
        assert_eq!(s.default_agent, "codex", "the rest of the file is read");
        for bad in [serde_json::json!(false), serde_json::json!("off"), serde_json::Value::Null] {
            let err = update(serde_json::json!({ "gardenAccess": bad, "defaultAgent": "grok" })).expect_err("refused");
            assert_eq!(err, GARDEN_ACCESS_ALWAYS_ON);
        }
        assert_eq!(load().default_agent, "codex", "a refused write writes nothing");
        let merged = update(serde_json::json!({ "gardenAccess": true })).expect("true is a no-op");
        assert!(merged.garden_access);
        assert!(reset().expect("reset").garden_access, "reset keeps it on");
    }

    /// K5 compliance (build-k5-report-card-r0-v1 §8, B-1): off by default,
    /// 365 / 14 days; the keys survive the load/update round-trip; a value
    /// out of range is refused with nothing written; evidence retention is
    /// never under 365 days.
    #[test]
    fn compliance_settings_default_off_and_round_trip() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let s = load();
        assert_eq!(s.compliance, ComplianceSettings::default());
        assert!(!s.compliance.enabled, "compliance is off by default");
        assert_eq!(s.compliance.retention_days, 365);
        assert_eq!(s.compliance.os_patch_days, 14);
        let from_old_file: AppSettings = serde_json::from_value(serde_json::json!({})).expect("empty file");
        assert!(!from_old_file.compliance.enabled);
        assert_eq!(from_old_file.compliance.retention_days, 365);
        let partial: ComplianceSettings = serde_json::from_value(serde_json::json!({"enabled": true})).expect("partial");
        assert_eq!((partial.retention_days, partial.os_patch_days), (365, 14), "missing keys take the defaults, not 0");

        let merged = update(serde_json::json!({ "compliance": { "enabled": true, "retentionDays": 400 } })).expect("valid");
        assert!(merged.compliance.enabled);
        assert_eq!(merged.compliance.retention_days, 400);
        assert_eq!(merged.compliance.os_patch_days, 14, "untouched key kept");
        let back = load();
        assert_eq!(back.compliance, merged.compliance, "keys survive the round-trip");
        let json = serde_json::to_value(&back).expect("ser");
        assert_eq!(json["compliance"]["retentionDays"], 400);
        assert_eq!(json["compliance"]["osPatchDays"], 14);

        for bad in [
            serde_json::json!({ "compliance": { "retentionDays": 29 } }),
            serde_json::json!({ "compliance": { "retentionDays": 3651 } }),
            serde_json::json!({ "compliance": { "osPatchDays": 0 } }),
            serde_json::json!({ "compliance": { "osPatchDays": 91 } }),
        ] {
            let err = update(bad.clone()).expect_err("out of range refused");
            assert!(err.contains("compliance."), "{bad}: {err}");
        }
        assert_eq!(load().compliance.retention_days, 400, "nothing written on refusal");

        let mut c = ComplianceSettings { retention_days: 30, ..ComplianceSettings::default() };
        assert_eq!(c.evidence_retention_days(), 365, "lowering the target never shortens evidence retention");
        c.retention_days = 3650;
        assert_eq!(c.evidence_retention_days(), 3650);
    }

    /// Settings → Tickets (0.45.4): both rules default to warn and no
    /// default assignee; update stores a valid rule and refuses any other
    /// string with nothing written.
    #[test]
    fn ticket_rules_default_warn_and_update_validates() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let s = load();
        assert_eq!(s.tickets, TicketSettings::default());
        assert_eq!(s.tickets.brief_policy, "warn");
        assert_eq!(s.tickets.assignee_policy, "warn");
        assert_eq!(s.tickets.default_assignee, "");
        let merged = update(serde_json::json!({
            "tickets": { "briefPolicy": "require", "defaultAssignee": "julie" }
        }))
        .expect("valid rule");
        assert_eq!(merged.tickets.brief_policy, "require");
        assert_eq!(merged.tickets.assignee_policy, "warn", "untouched key kept");
        assert_eq!(merged.tickets.default_assignee, "julie");
        let err = update(serde_json::json!({ "tickets": { "assigneePolicy": "maybe" } }))
            .expect_err("bad rule refused");
        assert!(err.contains("tickets.assigneePolicy must be one of off|warn|require"), "{err}");
        assert_eq!(load().tickets.assignee_policy, "warn", "nothing written on refusal");
        let rules = crate::feedback_brief::TicketRules::from_settings(&load().tickets);
        assert_eq!(rules.brief, crate::feedback_brief::TicketRule::Require);
        assert_eq!(rules.default_assignee.as_deref(), Some("julie"));
    }

    #[test]
    fn update_deep_merges_partial() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let mut s = AppSettings::default();
        s.terminal.font_family = "Fira Code".into();
        s.terminal.font_size = 15;
        save(&s).expect("save");
        let merged = update(serde_json::json!({
            "terminal": { "fontSize": 16 }
        }))
        .expect("update");
        // fontSize updates, the sibling fontFamily is kept by the deep merge.
        assert_eq!(merged.terminal.font_size, 16);
        assert_eq!(merged.terminal.font_family, "Fira Code");
        assert_eq!(load().terminal, merged.terminal, "the merge is on disk");
    }

    #[test]
    fn reset_writes_defaults() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let mut s = AppSettings::default();
        s.default_agent = "codex".into();
        save(&s).expect("save");
        let after = reset().expect("reset");
        assert_eq!(after.default_agent, "claude");
        let loaded = load();
        assert_eq!(loaded.default_agent, "claude");
    }

    /// A settings.json from an install that used the removed ngrok
    /// Companion server: a `companion` block with a token and a hash,
    /// beside ordinary settings.
    fn settings_with_companion_block() -> serde_json::Value {
        serde_json::json!({
            "defaultAgent": "codex",
            "terminal": { "fontFamily": "Fira Code", "fontSize": 15 },
            "pushGatewayToken": "gw-token-kept",
            "projectSettings": { "/work/acme": { "agentic": true } },
            "someFutureKey": [1, "two", { "three": 3.5 }],
            "companion": {
                "enabled": true,
                "autoStart": true,
                "username": "acme",
                "passwordHash": "$argon2id$v=19$m=19456,t=2,p=1$K2TESTsalt$K2TESThash",
                "passwordSet": true,
                "ngrokAuthToken": "K2TEST_NGROK_TOKEN",
                "ngrokDomain": "acme.example.test",
                "corsOrigins": ["https://acme.example.test"],
                "allowRemoteSpawn": true
            }
        })
    }

    /// An old file with a `companion` block still loads: the block is
    /// ignored and the rest of the file is read.
    #[test]
    fn a_file_with_the_old_companion_block_still_loads() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let raw = serde_json::to_string_pretty(&settings_with_companion_block()).expect("serialize");
        fs::write(settings_file(), raw).expect("write old file");
        let s = load();
        assert_eq!(s.default_agent, "codex");
        assert_eq!(s.terminal.font_family, "Fira Code");
        assert_eq!(s.terminal.font_size, 15);
        let on_wire = serde_json::to_value(&s).expect("to value");
        assert!(on_wire.get("companion").is_none(), "{on_wire}");
    }

    /// The boot scrub drops the `companion` block (token and hash with it),
    /// keeps every other key's value, writes the file owner-only, and a
    /// second run changes nothing.
    #[test]
    fn scrub_removes_the_companion_block_once_and_keeps_every_other_value() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let before = settings_with_companion_block();
        fs::write(settings_file(), serde_json::to_string_pretty(&before).expect("serialize")).expect("write old file");

        assert_eq!(scrub_legacy_companion_block(), Ok(true), "first run writes");
        let raw = fs::read_to_string(settings_file()).expect("read scrubbed file");
        assert!(!raw.contains("K2TEST_NGROK_TOKEN") && !raw.contains("argon2id"), "{raw}");
        let after: serde_json::Value = serde_json::from_str(&raw).expect("scrubbed file is JSON");
        let mut expected = before.as_object().expect("object").clone();
        expected.remove("companion");
        assert_eq!(after, serde_json::Value::Object(expected), "only the companion key goes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(settings_file()).expect("stat").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "owner-only after the rewrite");
        }
        assert!(!settings_file().with_extension("json.tmp").exists(), "no tmp file left behind");

        assert_eq!(scrub_legacy_companion_block(), Ok(false), "second run is a no-op");
        assert_eq!(fs::read_to_string(settings_file()).expect("read again"), raw, "file unchanged by the second run");
    }

    /// No file, a file without the key, and a file that isn't a JSON
    /// object are all left alone.
    #[test]
    fn scrub_leaves_files_without_the_block_alone() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(!settings_file().exists());
        assert_eq!(scrub_legacy_companion_block(), Ok(false), "no file");
        assert!(!settings_file().exists(), "no file created");
        for raw in ["{\"defaultAgent\": \"codex\"}", "not json", "[1, 2]"] {
            fs::write(settings_file(), raw).expect("write");
            assert_eq!(scrub_legacy_companion_block(), Ok(false), "{raw}");
            assert_eq!(fs::read_to_string(settings_file()).expect("read"), raw, "untouched: {raw}");
        }
    }

    /// "Your display name" (composer `from` attribution) must persist
    /// through save→load and through an `update()` deep-merge, and default
    /// to `None` on a fresh settings file (→ the route's "owner" fallback).
    #[test]
    fn owner_display_name_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        // Fresh file: defaults to None (route falls back to "owner").
        assert_eq!(load().owner_display_name, None);

        // save → load preserves an explicit value.
        let mut s = AppSettings::default();
        s.owner_display_name = Some("Rosita".to_string());
        save(&s).expect("save");
        assert_eq!(load().owner_display_name.as_deref(), Some("Rosita"));

        // update() deep-merge ingests the camelCase key like any other
        // field (the generic /cli/settings/update path), no bespoke route.
        let merged = update(serde_json::json!({
            "ownerDisplayName": "Captain"
        }))
        .expect("update");
        assert_eq!(merged.owner_display_name.as_deref(), Some("Captain"));
        assert_eq!(load().owner_display_name.as_deref(), Some("Captain"));

        // reset() clears it back to None.
        let after = reset().expect("reset");
        assert_eq!(after.owner_display_name, None);
    }

    /// Composer 1c (D4) — the remote-instruct opt-in must default OFF on a
    /// fresh settings file, persist through save→load, and ingest the
    /// camelCase `allowRemoteInstruct` key via the generic `update()`
    /// deep-merge (the /cli/settings/update path the toggle hits). Default
    /// MUST be OFF: it gates connect-user RCE-grade agent instruction.
    #[test]
    fn allow_remote_instruct_defaults_off_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        // Fresh file: the security default is OFF.
        assert!(!load().allow_remote_instruct);
        assert!(!AppSettings::default().allow_remote_instruct);

        // save → load preserves an explicit opt-in.
        let mut s = AppSettings::default();
        s.allow_remote_instruct = true;
        save(&s).expect("save");
        assert!(load().allow_remote_instruct);

        // update() deep-merge ingests the camelCase key like any other field.
        let merged = update(serde_json::json!({
            "allowRemoteInstruct": false
        }))
        .expect("update");
        assert!(!merged.allow_remote_instruct);
        assert!(!load().allow_remote_instruct);

        // reset() returns to the OFF default.
        let after = reset().expect("reset");
        assert!(!after.allow_remote_instruct);
    }

    /// Remote Session Layer 0 — the remote-sessions master switch must
    /// default OFF on a fresh settings file, persist through save→load,
    /// and ingest the camelCase `remoteSessionsEnabled` key via the
    /// generic `update()` deep-merge (the /cli/settings/update path the
    /// toggle hits). Default MUST be OFF: fail-closed independent of grants.
    #[test]
    fn remote_sessions_enabled_defaults_off_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        // Fresh file: the security default is OFF.
        assert!(!load().remote_sessions_enabled);
        assert!(!AppSettings::default().remote_sessions_enabled);

        // save → load preserves an explicit opt-in.
        let mut s = AppSettings::default();
        s.remote_sessions_enabled = true;
        save(&s).expect("save");
        assert!(load().remote_sessions_enabled);

        // update() deep-merge ingests the camelCase key like any other field.
        let merged = update(serde_json::json!({
            "remoteSessionsEnabled": false
        }))
        .expect("update");
        assert!(!merged.remote_sessions_enabled);
        assert!(!load().remote_sessions_enabled);

        // reset() returns to the OFF default.
        let after = reset().expect("reset");
        assert!(!after.remote_sessions_enabled);
    }

    /// Q2 — `agentHooks` defaults ON and round-trips like any field.
    #[test]
    fn agent_hooks_defaults_on_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(load().agent_hooks);
        assert!(AppSettings::default().agent_hooks);
        let merged = update(serde_json::json!({ "agentHooks": false })).expect("update");
        assert!(!merged.agent_hooks);
        assert!(!load().agent_hooks);
        let after = reset().expect("reset");
        assert!(after.agent_hooks);
    }

    /// Hosted web client Layer 0 — the web-client master switch must
    /// **default ON** on a fresh settings file (product default, PRD §6.7),
    /// persist through save→load, and ingest the camelCase
    /// `webClientEnabled` key via the generic `update()` deep-merge.
    /// Unlike remote-sessions (default OFF), the web client is a headline
    /// feature; the toggle is for owners who want the browser door shut.
    #[test]
    fn web_client_enabled_defaults_on_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        // Fresh file: the product default is ON.
        assert!(load().web_client_enabled);
        assert!(AppSettings::default().web_client_enabled);

        // save → load preserves an explicit opt-out.
        let mut s = AppSettings::default();
        s.web_client_enabled = false;
        save(&s).expect("save");
        assert!(!load().web_client_enabled);

        // update() deep-merge ingests the camelCase key like any other field.
        let merged = update(serde_json::json!({
            "webClientEnabled": true
        }))
        .expect("update");
        assert!(merged.web_client_enabled);
        assert!(load().web_client_enabled);

        // reset() returns to the ON default.
        let _ = update(serde_json::json!({ "webClientEnabled": false })).expect("off");
        let after = reset().expect("reset");
        assert!(after.web_client_enabled);
        assert!(load().web_client_enabled);
    }

    /// PRD boot-status-ghost §2.3 — `bootStatusPublic` is unset (→ compat)
    /// by default and stays ABSENT on disk across unrelated writes (so the
    /// later default flip reaches every box that never chose); it
    /// round-trips ghost/compat, `null` resets it, an unknown mode is
    /// refused loudly, and a corrupt on-disk value reads as ghost.
    #[test]
    fn boot_status_public_defaults_compat_stays_unset_and_validates() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert_eq!(BootStatusPublic::DEFAULT, BootStatusPublic::Compat, "0.46.3 ships compat");
        assert_eq!(load().boot_status_public, None);
        assert_eq!(load().boot_status_public(), BootStatusPublic::Compat);

        // An unrelated write must not persist the default.
        update(serde_json::json!({ "connectLoginIngress": "any" })).expect("unrelated write");
        assert_eq!(load().boot_status_public, None, "default must not be written back");
        let on_disk = serde_json::to_value(load()).expect("serialize");
        assert!(on_disk.get("bootStatusPublic").is_none(), "absent on the wire when unset: {on_disk}");

        let merged = update(serde_json::json!({ "bootStatusPublic": "ghost" })).expect("ghost");
        assert_eq!(merged.boot_status_public(), BootStatusPublic::Ghost);
        assert_eq!(load().boot_status_public(), BootStatusPublic::Ghost);
        assert_eq!(serde_json::to_value(load()).unwrap()["bootStatusPublic"], "ghost");

        let merged = update(serde_json::json!({ "bootStatusPublic": "compat" })).expect("compat");
        assert_eq!(merged.boot_status_public, Some("compat".to_string()));

        let err = update(serde_json::json!({ "bootStatusPublic": "invisible" }))
            .expect_err("unknown mode must be rejected");
        assert!(err.contains("compat|ghost"), "{err}");
        assert_eq!(load().boot_status_public, Some("compat".to_string()), "rejected write must not persist");

        let merged = update(serde_json::json!({ "bootStatusPublic": null })).expect("null resets");
        assert_eq!(merged.boot_status_public, None);
        assert_eq!(load().boot_status_public(), BootStatusPublic::DEFAULT);

        // A corrupt on-disk value (bypassing update) fails closed to ghost.
        let mut s = load();
        s.boot_status_public = Some("garbage".to_string());
        save(&s).expect("save raw");
        assert_eq!(load().boot_status_public(), BootStatusPublic::Ghost);
    }

    /// PRD connect-login-edge-only S1 — `connectLoginIngress` defaults to
    /// `edge`, round-trips `any`/`off` through save→load and `update()`,
    /// rejects an unknown mode loudly, and reads a corrupt on-disk value
    /// as `Edge` (fail closed).
    #[test]
    fn connect_login_ingress_defaults_edge_and_validates() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert_eq!(load().connect_login_ingress, "edge");
        assert_eq!(load().connect_login_ingress(), ConnectLoginIngress::Edge);
        assert_eq!(AppSettings::default().connect_login_ingress(), ConnectLoginIngress::Edge);

        let merged = update(serde_json::json!({ "connectLoginIngress": "any" })).expect("any");
        assert_eq!(merged.connect_login_ingress(), ConnectLoginIngress::Any);
        assert_eq!(load().connect_login_ingress(), ConnectLoginIngress::Any);

        let merged = update(serde_json::json!({ "connectLoginIngress": "off" })).expect("off");
        assert_eq!(merged.connect_login_ingress(), ConnectLoginIngress::Off);

        let err = update(serde_json::json!({ "connectLoginIngress": "wide-open" }))
            .expect_err("unknown mode must be rejected");
        assert!(err.contains("edge|any|off"), "{err}");
        assert_eq!(load().connect_login_ingress(), ConnectLoginIngress::Off, "rejected write must not persist");

        // A corrupt on-disk value (bypassing update) reads as Edge.
        let mut s = load();
        s.connect_login_ingress = "garbage".to_string();
        save(&s).expect("save raw");
        assert_eq!(load().connect_login_ingress(), ConnectLoginIngress::Edge);

        let after = reset().expect("reset");
        assert_eq!(after.connect_login_ingress(), ConnectLoginIngress::Edge);
    }

    /// F4 — the global completion-sound toggle must default ON, persist
    /// an explicit OFF through save→load (the pre-typed deep-merge
    /// dropped the key), and ingest the camelCase `completionSoundEnabled`
    /// key via `update()`.
    #[test]
    fn completion_sound_enabled_defaults_on_and_persists_off() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert!(load().completion_sound_enabled);
        assert!(AppSettings::default().completion_sound_enabled);

        let mut s = AppSettings::default();
        s.completion_sound_enabled = false;
        save(&s).expect("save");
        assert!(!load().completion_sound_enabled);

        let merged = update(serde_json::json!({
            "completionSoundEnabled": true
        }))
        .expect("update");
        assert!(merged.completion_sound_enabled);
        assert!(load().completion_sound_enabled);

        let off = update(serde_json::json!({ "completionSoundEnabled": false })).expect("off");
        assert!(!off.completion_sound_enabled);
        assert!(!load().completion_sound_enabled);

        let after = reset().expect("reset");
        assert!(after.completion_sound_enabled);
        assert!(load().completion_sound_enabled);
    }

    /// 0.46.1 — completion-sound volume + choice: defaults are today's
    /// chime at today's loudness; numbers clamp to 0–100; a bad write is
    /// refused and leaves the stored value alone; a bad value on disk
    /// reads as the default without losing the rest of the file.
    #[test]
    fn completion_sound_volume_and_choice_default_clamp_and_validate() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        let fresh = load();
        assert_eq!(fresh.completion_sound_volume, 50);
        assert_eq!(fresh.completion_sound, "chime");
        let wire = serde_json::to_value(&fresh).expect("serialize");
        assert_eq!(wire["completionSoundVolume"], 50);
        assert_eq!(wire["completionSound"], "chime");

        let s = update(serde_json::json!({ "completionSoundVolume": 80, "completionSound": "pop" }))
            .expect("set");
        assert_eq!(s.completion_sound_volume, 80);
        assert_eq!(s.completion_sound, "pop");
        assert_eq!(load().completion_sound_volume, 80);
        assert_eq!(load().completion_sound, "pop");

        let high = update(serde_json::json!({ "completionSoundVolume": 250 })).expect("high");
        assert_eq!(high.completion_sound_volume, 100);
        let low = update(serde_json::json!({ "completionSoundVolume": -7 })).expect("low");
        assert_eq!(low.completion_sound_volume, 0);
        let float = update(serde_json::json!({ "completionSoundVolume": 33.6 })).expect("float");
        assert_eq!(float.completion_sound_volume, 34);
        assert_eq!(load().completion_sound_volume, 34);

        let err = update(serde_json::json!({ "completionSoundVolume": "loud" }))
            .expect_err("a non-number volume must be refused");
        assert!(err.contains("completionSoundVolume"), "{err}");
        let err = update(serde_json::json!({ "completionSound": "airhorn" }))
            .expect_err("an unknown sound must be refused");
        assert!(err.contains("chime|soft|pop|ding|tick"), "{err}");
        assert_eq!(load().completion_sound_volume, 34, "refused write must not persist");
        assert_eq!(load().completion_sound, "pop", "refused write must not persist");

        for name in COMPLETION_SOUNDS {
            let s = update(serde_json::json!({ "completionSound": name })).expect("known sound");
            assert_eq!(s.completion_sound, *name);
        }

        // A hand-edited file with bad values reads as the defaults for
        // those two keys and keeps everything else.
        std::fs::write(
            settings_file(),
            r#"{"completionSoundVolume":"very","completionSound":"airhorn","defaultAgent":"codex"}"#,
        )
        .expect("write raw");
        let raw = load();
        assert_eq!(raw.completion_sound_volume, 50);
        assert_eq!(raw.completion_sound, "chime");
        assert_eq!(raw.default_agent, "codex", "one bad value must not reset the file");
    }

    /// DNS K1 — the dns-manage opt-in must default OFF on a fresh settings
    /// file, persist through save→load, and ingest the camelCase
    /// `dnsManageEnabled` key via the generic `update()` deep-merge (the
    /// /cli/settings/update path the toggle hits). Default MUST be OFF:
    /// it gates agent DNS mutation (high-impact zone writes).
    #[test]
    fn dns_manage_enabled_defaults_off_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        // Fresh file: the security default is OFF.
        assert!(!load().dns_manage_enabled);
        assert!(!AppSettings::default().dns_manage_enabled);

        // save → load preserves an explicit opt-in.
        let mut s = AppSettings::default();
        s.dns_manage_enabled = true;
        save(&s).expect("save");
        assert!(load().dns_manage_enabled);

        // update() deep-merge ingests the camelCase key like any other field.
        let merged = update(serde_json::json!({
            "dnsManageEnabled": false
        }))
        .expect("update");
        assert!(!merged.dns_manage_enabled);
        assert!(!load().dns_manage_enabled);

        // reset() returns to the OFF default.
        let after = reset().expect("reset");
        assert!(!after.dns_manage_enabled);
    }

    /// C1 (0.40.45) — agents-can-create-connections opt-in must default OFF,
    /// persist through save→load, and ingest camelCase
    /// `agentsCanCreateConnections` via `update()` deep-merge.
    #[test]
    fn agents_can_create_connections_defaults_off_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert!(!load().agents_can_create_connections);
        assert!(!AppSettings::default().agents_can_create_connections);

        let mut s = AppSettings::default();
        s.agents_can_create_connections = true;
        save(&s).expect("save");
        assert!(load().agents_can_create_connections);

        let merged = update(serde_json::json!({
            "agentsCanCreateConnections": false
        }))
        .expect("update");
        assert!(!merged.agents_can_create_connections);
        assert!(!load().agents_can_create_connections);

        let after = reset().expect("reset");
        assert!(!after.agents_can_create_connections);
    }

    /// Federation toggle-topology consolidation (UI-only move of the
    /// remote-instruct toggle to the K2 Connect page) — the MIGRATION is
    /// IDENTITY: neither key is renamed, no default changes, and the two
    /// flags stay independent, so every pre-update settings.json keeps its
    /// exact effective behavior. This test locks all four old flag
    /// combinations: a 0.40.x-shaped file (the same camelCase keys the
    /// /cli/settings/update deep-merge writes) must load back to the same
    /// pair, and updating one flag must never touch the other. A key
    /// rename or a coupled write would fail here loudly.
    #[test]
    fn federation_and_remote_instruct_flags_survive_update_unchanged() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        for (fed, instruct) in [(false, false), (false, true), (true, false), (true, true)] {
            // Persist the old-file shape via the same generic deep-merge
            // path the toggles hit.
            update(serde_json::json!({
                "federationEnabled": fed,
                "allowRemoteInstruct": instruct,
            }))
            .expect("update");
            let s = load();
            assert_eq!(
                s.federation_enabled, fed,
                "federationEnabled must round-trip unchanged for ({fed},{instruct})"
            );
            assert_eq!(
                s.allow_remote_instruct, instruct,
                "allowRemoteInstruct must round-trip unchanged for ({fed},{instruct})"
            );

            // Flipping ONE flag must leave the other exactly as persisted —
            // the toggles are independent gates (federation surface vs
            // delivery consent), never a coupled write.
            let merged = update(serde_json::json!({ "federationEnabled": !fed })).expect("update");
            assert_eq!(merged.federation_enabled, !fed);
            assert_eq!(
                merged.allow_remote_instruct, instruct,
                "toggling federationEnabled must not touch allowRemoteInstruct"
            );
            let merged =
                update(serde_json::json!({ "allowRemoteInstruct": !instruct })).expect("update");
            assert_eq!(merged.allow_remote_instruct, !instruct);
            assert_eq!(
                merged.federation_enabled, !fed,
                "toggling allowRemoteInstruct must not touch federationEnabled"
            );
        }
    }

    /// 0.40.43 (1c) — the public `/v1` API switch must default OFF on a
    /// fresh settings file, ingest the camelCase `apiEnabled` key via the
    /// generic `update()` deep-merge (the /cli/settings/update path the
    /// toggle hits), round-trip through save→load, and return to OFF on
    /// reset. Default MUST be OFF: the external `/v1` surface stays dark
    /// unless the owner (or the K2_API env flag) explicitly enables it.
    /// Also exercises the runtime mirror pair (`set_api_enabled` /
    /// `api_enabled_setting`) the daemon syncs at boot + on update.
    #[test]
    fn api_enabled_defaults_off_and_round_trips() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert!(!load().api_enabled, "apiEnabled must default OFF");

        let merged = update(serde_json::json!({ "apiEnabled": true })).expect("update");
        assert!(merged.api_enabled, "update must ingest camelCase apiEnabled");
        assert!(load().api_enabled, "apiEnabled must persist through save→load");

        let after = reset().expect("reset");
        assert!(!after.api_enabled, "reset must return apiEnabled to OFF");

        // Runtime mirror: pure atomic, defaults OFF, flips both ways.
        assert!(!api_enabled_setting(), "mirror must default OFF");
        set_api_enabled(true);
        assert!(api_enabled_setting(), "mirror must reflect set(true)");
        set_api_enabled(false);
        assert!(!api_enabled_setting(), "mirror must reflect set(false)");
    }

    #[test]
    fn airgap_and_listen_lan_default_off_and_round_trip() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert!(!load().airgap, "airgap must default OFF");
        assert!(!load().listen_lan, "listenLan must default OFF");
        assert!(!AppSettings::default().airgap);
        assert!(!AppSettings::default().listen_lan);

        let merged = update(serde_json::json!({ "airgap": true, "listenLan": true }))
            .expect("update");
        assert!(merged.airgap, "update must ingest airgap");
        assert!(merged.listen_lan, "update must ingest camelCase listenLan");
        let loaded = load();
        assert!(loaded.airgap, "airgap must persist through save→load");
        assert!(loaded.listen_lan, "listenLan must persist through save→load");

        let after = reset().expect("reset");
        assert!(!after.airgap, "reset must return airgap to OFF");
        assert!(!after.listen_lan, "reset must return listenLan to OFF");
    }

    /// Heartbeat S6 — Keep awake defaults Off, takes the three modes
    /// through the generic update, refuses anything else loudly, and a
    /// declined lid dialog is remembered.
    /// Compute auto-placement's ranking switch (prd-compute-auto-placement-v1
    /// CP-A18): v2 by default, also for a settings file written before it
    /// existed; v1 and v2 round-trip; anything else is refused and keeps
    /// what was there.
    #[test]
    fn compute_placement_defaults_to_v2_and_refuses_other_values() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert_eq!(AppSettings::default().compute_placement, "v2");
        ensure_dir();
        fs::write(settings_file(), r#"{"computePreview": true}"#).unwrap();
        assert_eq!(load().compute_placement, "v2", "an older file reads as v2");
        for wire in ["v1", "v2", "v1"] {
            let merged = update(serde_json::json!({ "computePlacement": wire })).expect("update");
            assert_eq!(merged.compute_placement, wire);
            assert_eq!(load().compute_placement, wire, "{wire} must persist");
        }
        let err = update(serde_json::json!({ "computePlacement": "v3" })).expect_err("v3 must be refused");
        assert!(err.contains("v1|v2"), "{err}");
        assert_eq!(load().compute_placement, "v1", "a refused write changes nothing");
    }

    /// Settings → Cores → Multiplayer: every core is off on a fresh box and
    /// in an older file; known ids round-trip and merge per core; an unknown
    /// id or a non-boolean is refused with nothing written (the file is read
    /// back); reset turns every core off.
    #[test]
    fn multiplayer_cores_default_off_merge_per_core_and_refuse_bad_writes() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(AppSettings::default().multiplayer_cores.is_empty(), "a fresh box: every core off");
        ensure_dir();
        fs::write(settings_file(), r#"{"computePreview": true}"#).unwrap();
        let s = load();
        for c in crate::docs_cores::CORES {
            assert!(!crate::docs_cores::is_on(&s.multiplayer_cores, c.id), "an older file: {} off", c.id);
        }
        update(serde_json::json!({ "multiplayerCores": { "markdown": true } })).expect("markdown on");
        let merged = update(serde_json::json!({ "multiplayerCores": { "text": true } })).expect("text on");
        assert_eq!(merged.multiplayer_cores.get("markdown"), Some(&true), "one core per write; the others stay");
        assert_eq!(merged.multiplayer_cores.get("text"), Some(&true));
        let before = fs::read_to_string(settings_file()).unwrap();
        let err = update(serde_json::json!({ "multiplayerCores": { "word": true }, "defaultAgent": "codex" }))
            .expect_err("an unknown core");
        assert_eq!(err, "multiplayerCores.word: no such core (markdown, text, any-file, board, slides, timeline, fab, blend, cad)");
        let err = update(serde_json::json!({ "multiplayerCores": { "markdown": "off" } })).expect_err("not a bool");
        assert!(err.contains("must be true or false"), "{err}");
        let err = update(serde_json::json!({ "multiplayerCores": "markdown" })).expect_err("not an object");
        assert!(err.contains("must be an object"), "{err}");
        assert_eq!(fs::read_to_string(settings_file()).unwrap(), before, "a refused write changes nothing on disk");
        assert!(reset().expect("reset").multiplayer_cores.is_empty(), "reset turns every core off");
    }

    #[test]
    fn keep_awake_modes_round_trip_and_bad_mode_is_refused() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();

        assert_eq!(load().keep_awake.mode(), KeepAwakeMode::Off);
        assert_eq!(AppSettings::default().keep_awake.mode, "off");
        for (wire, mode) in [
            ("working", KeepAwakeMode::Working),
            ("always", KeepAwakeMode::Always),
            ("off", KeepAwakeMode::Off),
        ] {
            let merged = update(serde_json::json!({ "keepAwake": { "mode": wire } })).expect("update");
            assert_eq!(merged.keep_awake.mode(), mode);
            assert_eq!(load().keep_awake.mode(), mode, "{wire} must persist");
            assert_eq!(mode.as_wire(), wire);
        }

        let err = update(serde_json::json!({ "keepAwake": { "mode": "sometimes" } }))
            .expect_err("an unknown mode must be refused");
        assert!(err.contains("off|working|always"), "{err}");
        assert_eq!(load().keep_awake.mode(), KeepAwakeMode::Off, "a refused write changes nothing");

        let merged = update(serde_json::json!({ "keepAwake": { "lidDialogDeclined": true } })).expect("update");
        assert!(merged.keep_awake.lid_dialog_declined);
        assert_eq!(merged.keep_awake.mode(), KeepAwakeMode::Off, "a partial update keeps the mode");

        // A hand-edited unknown mode reads as Off, never as a hold.
        let odd = KeepAwakeSettings { mode: "maybe".into(), lid_dialog_declined: false, lid_closed: None };
        assert_eq!(odd.mode(), KeepAwakeMode::Off);
    }

    /// The retired local LLM settings (`aiAssistantEnabled`,
    /// `useLlmHitlDetection`) are no longer fields. A settings.json that
    /// still carries them must load with every other value intact (no
    /// fall back to defaults), and the next save drops them.
    #[test]
    fn retired_local_llm_keys_still_load() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        let raw = r#"{"defaultAgent": "codex", "aiAssistantEnabled": true, "useLlmHitlDetection": true}"#;
        fs::write(settings_file(), raw).expect("write old settings");
        let s = load();
        assert_eq!(s.default_agent, "codex");
        save(&s).expect("save");
        let stored = stored_json();
        assert_eq!(stored["defaultAgent"], "codex");
        assert!(stored.get("aiAssistantEnabled").is_none());
        assert!(stored.get("useLlmHitlDetection").is_none());
    }

    #[test]
    fn legacy_projects_key_migrates_in_memory() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        let raw = r#"{"projects": {"abc": {"foo": "bar"}}}"#;
        fs::write(settings_file(), raw).expect("write legacy");
        let s = load();
        assert!(s.project_settings.contains_key("abc"));
    }

    // ── 0.46.3: appsPreview → apps (Apps on for real) ──────────────

    fn stored_json() -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(settings_file()).expect("read settings")).expect("settings JSON")
    }

    #[test]
    fn apps_default_on_and_process_engine_default_off() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::remove("K2_APPS");
        let d = AppSettings::default();
        assert!(d.apps, "Apps (beta) default ON");
        assert!(!d.apps_process_engine, "the unwalled process engine default OFF");
        let s = load();
        assert!(s.apps);
        assert!(!s.apps_process_engine);
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["apps"], true);
        assert_eq!(v["appsProcessEngine"], false);
        assert!(v.get("appsPreview").is_none(), "the old name is never written");
        // 0.46.3: the automatic box prep follows its reviewed default (OFF
        // until design-apps-auto-prepare-0463 is signed off); a settings
        // file written before it existed gets the same default.
        assert!(!crate::deploy::AUTO_PREPARE_DEFAULT, "auto-prepare stays off until its design is signed off");
        assert_eq!(d.apps_auto_prepare, crate::deploy::AUTO_PREPARE_DEFAULT);
        assert_eq!(v["appsAutoPrepare"], crate::deploy::AUTO_PREPARE_DEFAULT);
        assert_eq!(s.apps_auto_prepare, crate::deploy::AUTO_PREPARE_DEFAULT);
    }

    #[test]
    fn a_stored_apps_preview_false_reads_as_unset_and_turns_apps_on() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::remove("K2_APPS");
        ensure_dir();
        fs::write(settings_file(), r#"{"appsPreview": false, "computePreview": true}"#).unwrap();
        let s = load();
        assert!(s.apps, "0.46.2 always wrote appsPreview:false; it means never touched");
        assert!(!s.apps_process_engine, "no preview opt-in: no unwalled engine");
        assert!(s.compute_preview, "other keys are kept");
    }

    #[test]
    fn a_stored_apps_preview_true_carries_the_process_engine_opt_in() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::remove("K2_APPS");
        ensure_dir();
        fs::write(settings_file(), r#"{"appsPreview": true}"#).unwrap();
        let s = load();
        assert!(s.apps);
        assert!(s.apps_process_engine, "the preview WAS the process engine: the owner's opt-in carries over");
    }

    #[test]
    fn k2_apps_env_at_migration_time_carries_the_process_engine_opt_in() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::set("K2_APPS", "1");
        ensure_dir();
        fs::write(settings_file(), r#"{"appsPreview": false}"#).unwrap();
        let s = load();
        assert!(s.apps);
        assert!(s.apps_process_engine, "K2_APPS=1 was the preview opt-in on headless boxes");
    }

    #[test]
    fn a_stored_apps_key_wins_and_is_never_migrated_again() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::set("K2_APPS", "1");
        ensure_dir();
        fs::write(settings_file(), r#"{"apps": false, "appsProcessEngine": false}"#).unwrap();
        let s = load();
        assert!(!s.apps, "an owner's later off sticks");
        assert!(!s.apps_process_engine, "env at load time doesn't re-open the process engine once migrated");
        fs::write(settings_file(), r#"{"apps": false, "appsPreview": true}"#).unwrap();
        let s = load();
        assert!(!s.apps, "apps wins over a stray appsPreview");
        assert!(!s.apps_process_engine);
    }

    #[test]
    fn migrate_legacy_apps_switch_rewrites_once() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::remove("K2_APPS");
        assert!(!migrate_legacy_apps_switch().unwrap(), "no file: nothing to do");
        ensure_dir();
        fs::write(settings_file(), r#"{"appsPreview": true, "defaultAgent": "codex"}"#).unwrap();
        assert!(migrate_legacy_apps_switch().unwrap(), "a 0.46.2 file is rewritten");
        let v = stored_json();
        assert_eq!(v["apps"], true);
        assert_eq!(v["appsProcessEngine"], true);
        assert!(v.get("appsPreview").is_none(), "{v}");
        assert_eq!(v["defaultAgent"], "codex");
        assert!(!migrate_legacy_apps_switch().unwrap(), "the second boot does nothing");
        update(serde_json::json!({"apps": false})).unwrap();
        assert!(!migrate_legacy_apps_switch().unwrap());
        assert!(!load().apps, "off sticks across boots");
    }

    // ── permission cards on by default (0.46.11) ────────────────────

    fn no_off_on_record() -> bool {
        false
    }

    fn owner_off_on_record() -> bool {
        true
    }

    fn not_in_use() -> bool {
        false
    }

    fn in_use() -> bool {
        true
    }

    /// 0.46.11: a brand-new server (no settings file, nothing in use) gets
    /// the Get started list and Kessel at first run on, written once; the
    /// owner's later off survives every restart.
    #[test]
    fn a_new_server_starts_with_the_checklist_and_kessel_on_once() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(!settings_file().exists());
        assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::TurnedOn);
        let v = stored_json();
        assert_eq!(v["setupChecklist"], true, "{v}");
        assert_eq!(v["kesselFirstRun"], true, "{v}");
        let s = load();
        assert!(s.setup_checklist && s.kessel_first_run);
        assert!(s.permission_cards, "permission cards keep their default");
        assert_eq!(
            apply_permission_cards_default(&no_off_on_record).unwrap(),
            PermissionCardsDefault::AlreadyApplied,
            "the permission-cards pass leaves a new server's file alone"
        );
        assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::HasFile, "once");

        // The owner turns both off: a restart (the pass again) keeps them off.
        update(serde_json::json!({"setupChecklist": false, "kesselFirstRun": false})).expect("off");
        for _ in 0..2 {
            assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::HasFile);
            let s = load();
            assert!(!s.setup_checklist && !s.kessel_first_run, "the owner's off stays off");
        }
    }

    /// An existing settings file that leaves the keys out (any server from
    /// before 0.46.11) reads both as off and is never rewritten to on.
    #[test]
    fn an_existing_settings_file_without_the_keys_keeps_both_off() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        let raw = r#"{"defaultAgent": "codex", "apps": true}"#;
        fs::write(settings_file(), raw).unwrap();
        let s = load();
        assert!(!s.setup_checklist && !s.kessel_first_run, "missing keys read as off");
        assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::HasFile);
        assert_eq!(fs::read_to_string(settings_file()).unwrap(), raw, "the file is untouched");
        let s = load();
        assert!(!s.setup_checklist && !s.kessel_first_run);
    }

    /// A server in use that never saved a settings file stays off, and
    /// nothing is written.
    #[test]
    fn a_server_in_use_with_no_settings_file_stays_off() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        for _ in 0..2 {
            assert_eq!(apply_new_server_defaults(&in_use).unwrap(), NewServerDefaults::InUse);
            assert!(!settings_file().exists(), "nothing written");
            let s = load();
            assert!(!s.setup_checklist && !s.kessel_first_run);
        }
    }

    #[test]
    fn a_fresh_server_has_permission_cards_on() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(!settings_file().exists());
        assert!(load().permission_cards, "no settings file: permission cards are on");
        assert!(AppSettings::default().permission_cards, "the default is on");
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::NoFile);
        assert!(!settings_file().exists(), "the pass writes nothing for a fresh server");
        // A file written by this version (any first save) holds it on.
        update(serde_json::json!({"defaultAgent": "codex"})).unwrap();
        assert_eq!(stored_json()["permissionCards"], true);
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::KeptOn);
        assert!(load().permission_cards);
    }

    #[test]
    fn an_unset_switch_on_an_existing_server_turns_on_once() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        // A file from before 0.46.3: no key at all.
        fs::write(settings_file(), r#"{"defaultAgent": "codex", "apps": true}"#).unwrap();
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::TurnedOn);
        let v = stored_json();
        assert_eq!(v["permissionCards"], true, "{v}");
        assert_eq!(v[PERMISSION_CARDS_DEFAULT_KEY], true, "{v}");
        assert_eq!(v["defaultAgent"], "codex", "every other key is kept: {v}");
        assert_eq!(v.as_object().unwrap().len(), 4, "nothing else is added: {v}");
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::AlreadyApplied);

        // 0.46.3 to 0.46.10 wrote `false` on every save, with no sign a
        // person chose it: on, once.
        fs::write(settings_file(), r#"{"defaultAgent": "codex", "permissionCards": false}"#).unwrap();
        assert!(!load().permission_cards, "the stored off reads as off before the pass");
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::TurnedOn);
        assert!(load().permission_cards);
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::AlreadyApplied);
        assert!(load().permission_cards);
    }

    #[test]
    fn an_owners_off_survives_the_update_and_every_later_boot() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        // 0.46.10: stored off, and the Access Audit says a person turned it off.
        fs::write(settings_file(), r#"{"defaultAgent": "codex", "permissionCards": false}"#).unwrap();
        assert_eq!(
            apply_permission_cards_default(&owner_off_on_record).unwrap(),
            PermissionCardsDefault::KeptOffByOwner
        );
        assert!(!load().permission_cards, "the owner's off stays off");
        assert_eq!(stored_json()[PERMISSION_CARDS_DEFAULT_KEY], true, "and the pass is done");
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::AlreadyApplied);
        assert!(!load().permission_cards);

        // After the pass turned it on, the owner turns it off: never re-flipped.
        fs::write(settings_file(), r#"{"permissionCards": false}"#).unwrap();
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::TurnedOn);
        update(serde_json::json!({"permissionCards": false})).unwrap();
        for _ in 0..3 {
            assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::AlreadyApplied);
            assert!(!load().permission_cards, "off sticks across boots");
        }

        // A fresh 0.46.11 server whose owner turned it off before any pass
        // ran: the write itself marks the choice.
        fs::remove_file(settings_file()).unwrap();
        update(serde_json::json!({"permissionCards": false})).unwrap();
        assert_eq!(stored_json()[PERMISSION_CARDS_DEFAULT_KEY], true);
        assert_eq!(apply_permission_cards_default(&no_off_on_record).unwrap(), PermissionCardsDefault::AlreadyApplied);
        assert!(!load().permission_cards);
    }

    /// 0.46.20 (prd-permission-card-tiers-v1 S10): two kinds of card on by
    /// default. A fresh server reads on with nothing written (bite: the
    /// serde default back to off).
    #[test]
    fn card_tiers_default_on_for_a_fresh_server() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(AppSettings::default().card_tiers, "the default is on");
        assert!(load().card_tiers, "no settings file: on");
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::NoFile);
        assert!(!settings_file().exists(), "the pass writes nothing for a fresh server");
        assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::TurnedOn);
        assert_eq!(stored_json()[CARD_TIERS_DEFAULT_KEY], true, "a new server's file is already marked");
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::AlreadyApplied, "no notice for a new server");
        assert!(load().card_tiers);
    }

    /// Every server before 0.46.20 has no `cardTiers` key: on, once, and
    /// every other key kept (bite: skip the pass's write).
    #[test]
    fn card_tiers_turn_on_once_on_an_existing_server() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        fs::write(settings_file(), r#"{"defaultAgent": "codex", "permissionCards": false, "generalCards": false}"#).unwrap();
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::TurnedOn);
        let v = stored_json();
        assert_eq!(v["cardTiers"], true, "{v}");
        assert_eq!(v[CARD_TIERS_DEFAULT_KEY], true, "{v}");
        assert_eq!(v["permissionCards"], false, "the admin switch is untouched: {v}");
        assert_eq!(v["generalCards"], false, "a person's general off is untouched: {v}");
        assert_eq!(v["defaultAgent"], "codex", "{v}");
        assert_eq!(v.as_object().unwrap().len(), 5, "nothing else is added: {v}");
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::AlreadyApplied);

        // The preview wrote `false` on every save, with no sign a person
        // chose it: on, once.
        fs::write(settings_file(), r#"{"cardTiers": false}"#).unwrap();
        assert!(!load().card_tiers, "the stored off reads as off before the pass");
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::TurnedOn);
        assert!(load().card_tiers);

        // A person turned the preview on: kept, no notice.
        fs::write(settings_file(), r#"{"cardTiers": true}"#).unwrap();
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::KeptOn);
        assert!(load().card_tiers);
    }

    /// A person's recorded off survives the pass and every later boot
    /// (bite: drop the Access Audit tie-breaker; or don't mark a person's
    /// write).
    #[test]
    fn card_tiers_a_persons_off_sticks() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        fs::write(settings_file(), r#"{"cardTiers": false}"#).unwrap();
        assert_eq!(apply_card_tiers_default(&owner_off_on_record).unwrap(), CardTiersDefault::KeptOffByOwner);
        assert!(!load().card_tiers, "the owner's off stays off");
        assert_eq!(stored_json()[CARD_TIERS_DEFAULT_KEY], true, "and the pass is done");
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::AlreadyApplied);
        assert!(!load().card_tiers);

        // On by the pass, then a person turns it off: never re-flipped.
        fs::write(settings_file(), r#"{}"#).unwrap();
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::TurnedOn);
        update(serde_json::json!({"cardTiers": false})).unwrap();
        for _ in 0..3 {
            assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::AlreadyApplied);
            assert!(!load().card_tiers, "off sticks across boots");
        }

        // Off before any pass ran: the write itself marks the choice.
        fs::remove_file(settings_file()).unwrap();
        update(serde_json::json!({"cardTiers": false})).unwrap();
        assert_eq!(stored_json()[CARD_TIERS_DEFAULT_KEY], true);
        assert_eq!(apply_card_tiers_default(&no_off_on_record).unwrap(), CardTiersDefault::AlreadyApplied);
        assert!(!load().card_tiers);
    }

    /// 0.47.5: one usage record per token is the default. A fresh server
    /// reads on with nothing written; a new server's file is marked (bite:
    /// the serde default or `Default` back to off).
    #[test]
    fn usage_single_record_default_on_for_a_fresh_server() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        assert!(AppSettings::default().usage_single_record, "the default is on");
        assert!(load().usage_single_record, "no settings file: on");
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::NoFile);
        assert!(!settings_file().exists(), "the pass writes nothing for a fresh server");
        assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::TurnedOn);
        assert_eq!(stored_json()[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "a new server's file is already marked");
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
        assert!(load().usage_single_record);
        // A file from before the key existed reads on.
        fs::write(settings_file(), r#"{"defaultAgent": "codex"}"#).unwrap();
        assert!(load().usage_single_record, "a file without the key reads the new default");
    }

    /// An existing install that never chose: every save wrote the old
    /// default (`false`), so the pass turns it on once and keeps every
    /// other key (bite: skip the pass's write).
    #[test]
    fn usage_single_record_turns_on_once_on_an_existing_server() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        fs::write(settings_file(), r#"{"defaultAgent": "codex", "usageSingleRecord": false}"#).unwrap();
        assert!(!load().usage_single_record, "the stored off reads as off before the pass");
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::TurnedOn);
        let v = stored_json();
        assert_eq!(v["usageSingleRecord"], true, "{v}");
        assert_eq!(v[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "{v}");
        assert_eq!(v["defaultAgent"], "codex", "{v}");
        assert_eq!(v.as_object().unwrap().len(), 3, "nothing else is added: {v}");
        assert!(load().usage_single_record);
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);

        // A person turned the preview on: kept.
        fs::write(settings_file(), r#"{"usageSingleRecord": true}"#).unwrap();
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::KeptOn);
        assert!(load().usage_single_record);
    }

    /// Off still works: a person's off after the pass, or before any pass
    /// ran, survives every later boot (bite: don't mark a person's write).
    #[test]
    fn usage_single_record_a_persons_off_sticks() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        ensure_dir();
        fs::write(settings_file(), r#"{}"#).unwrap();
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::TurnedOn);
        update(serde_json::json!({"usageSingleRecord": false})).unwrap();
        for _ in 0..3 {
            assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
            assert!(!load().usage_single_record, "off sticks across boots");
        }

        fs::remove_file(settings_file()).unwrap();
        update(serde_json::json!({"usageSingleRecord": false})).unwrap();
        assert_eq!(stored_json()[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "the write itself marks the choice");
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
        assert!(!load().usage_single_record);
    }

    #[test]
    fn an_old_client_sending_apps_preview_maps_to_apps_before_the_merge() {
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let _env = crate::test_env::EnvVar::remove("K2_APPS");
        ensure_dir();
        fs::write(settings_file(), r#"{"apps": true}"#).unwrap();
        // The stored file has `apps`; an old client sends `appsPreview`.
        // Merging both names would be a serde duplicate-field error.
        let s = update(serde_json::json!({"appsPreview": false})).expect("no duplicate-field error");
        assert!(!s.apps);
        assert!(!s.apps_process_engine, "appsPreview never means the process engine");
        let v = stored_json();
        assert_eq!(v["apps"], false);
        assert!(v.get("appsPreview").is_none(), "{v}");
        let s = update(serde_json::json!({"appsPreview": true})).unwrap();
        assert!(s.apps);
        assert!(!s.apps_process_engine, "an old client's on opens Apps, never the unwalled engine");
        let s = update(serde_json::json!({"apps": false, "appsPreview": true})).unwrap();
        assert!(!s.apps, "apps wins when a caller sends both");
    }

    /// Voice rooms (prd-k2-voice-rooms-v1, lane B): both previews default
    /// OFF, the room count defaults to 1 and only 0–10 is kept.
    #[test]
    fn voice_rooms_keys_default_off_and_the_count_is_0_to_10() {
        use serde_json::json;
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let d = AppSettings::default();
        assert!(!d.voice_rooms_preview && !d.voice_tunnel_preview, "both previews default OFF");
        assert_eq!(d.voice_rooms_count, 1);
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!((v["voiceRoomsPreview"].clone(), v["voiceTunnelPreview"].clone(), v["voiceRoomsCount"].clone()), (json!(false), json!(false), json!(1)));
        // A file written before the keys existed reads the same defaults.
        ensure_dir();
        fs::write(settings_file(), r#"{"apps": true}"#).unwrap();
        let s = load();
        assert!(!s.voice_rooms_preview && !s.voice_tunnel_preview);
        assert_eq!(s.voice_rooms_count, 1);
        let s = update(json!({"voiceRoomsCount": 10, "voiceRoomsPreview": true})).expect("10 is the most");
        assert_eq!((s.voice_rooms_count, s.voice_rooms_preview), (10, true));
        let s = update(json!({"voiceRoomsCount": 0})).expect("0 hosts nothing");
        assert_eq!(s.voice_rooms_count, 0);
        let e = update(json!({"voiceRoomsCount": 11})).expect_err("11 is refused");
        assert!(e.contains("voiceRoomsCount must be 0-10"), "{e}");
        assert!(update(json!({"voiceRoomsCount": -1})).is_err(), "negative is refused");
        assert_eq!(load().voice_rooms_count, 0, "a refused write keeps the old value");
    }

    /// Video in voice rooms: on by default, an old file without the key
    /// reads on, and the owner's write of false is kept.
    #[test]
    fn video_rooms_preview_defaults_on_and_keeps_false() {
        use serde_json::json;
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let d = AppSettings::default();
        assert!(d.video_rooms_preview, "video defaults ON");
        assert_eq!(serde_json::to_value(&d).unwrap()["videoRoomsPreview"], json!(true));
        ensure_dir();
        fs::write(settings_file(), r#"{"apps": true}"#).unwrap();
        assert!(load().video_rooms_preview, "a file without the key reads on");
        let s = update(json!({"videoRoomsPreview": false})).expect("the write is kept");
        assert!(!s.video_rooms_preview);
        assert!(!load().video_rooms_preview, "the owner's false survives a reload");
    }

    /// 0.46.13: the server's default model per harness. Absent (and not
    /// written) by default; a write is kept trimmed, "" clears one harness,
    /// and an unknown harness or a non-token id is refused with nothing kept.
    #[test]
    fn default_models_are_kept_cleared_and_checked() {
        use serde_json::json;
        let _g = TEST_LOCK.lock();
        let _home = HomeGuard::new();
        let wire = serde_json::to_value(AppSettings::default()).unwrap();
        assert!(wire.get(DEFAULT_MODELS_KEY).is_none(), "never written while empty: {wire}");
        assert_eq!(server_default_model("claude --dangerously-skip-permissions"), None);

        let s = update(json!({"defaultModels": {"claude": " opus ", "codex": "gpt-5.3-codex"}})).expect("kept");
        assert_eq!(s.default_models.get("claude").map(String::as_str), Some("opus"));
        assert_eq!(server_default_model("/usr/local/bin/claude --dangerously-skip-permissions").as_deref(), Some("opus"));
        assert_eq!(server_default_model("codex --yolo").as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(server_default_model("grok"), None, "a harness with no default");
        assert_eq!(server_default_model("bash"), None, "not a harness");

        let s = update(json!({"defaultModels": {"claude": ""}})).expect("clears one");
        assert!(!s.default_models.contains_key("claude"), "{:?}", s.default_models);
        assert_eq!(s.default_models.get("codex").map(String::as_str), Some("gpt-5.3-codex"), "the other stays");
        assert_eq!(server_default_model("claude"), None);

        let e = update(json!({"defaultModels": {"vim": "x"}})).expect_err("unknown harness");
        assert!(e.contains("unknown harness"), "{e}");
        let e = update(json!({"defaultModels": {"claude": "opus; rm -rf /"}})).expect_err("not one token");
        assert!(e.contains("not a model id"), "{e}");
        let e = update(json!({"defaultModels": {"claude": "--settings"}})).expect_err("a flag is not a model");
        assert!(e.contains("not a model id"), "{e}");
        let e = update(json!({"defaultModels": "opus"})).expect_err("not an object");
        assert!(e.contains("must be an object"), "{e}");
        assert_eq!(load().default_models.get("codex").map(String::as_str), Some("gpt-5.3-codex"), "refusals keep the old value");
        assert!(valid_model_id("sonnet[1m]") && valid_model_id("claude-opus-5-5") && !valid_model_id("a b"));
    }
}

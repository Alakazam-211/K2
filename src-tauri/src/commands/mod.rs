pub mod projects;
// Plan B cleanup — `workspaces`, `focus_groups`, `workspace_sections`,
// `agents` (presets), `git`, `states`, `workspace_layouts`, `timer`
// command files deleted. Every command they held routed daemon data and
// the renderer now reaches that data host-aware via `daemonCli*` →
// `/cli/*` on the active daemon. No host-only/lifecycle command remained
// in any of these modules, so the whole files were removed.
pub mod settings;
// Phase 2 Unit 2 — `assistant` command shims deleted. The renderer
// hits `/cli/llm/*` on k2-daemon directly; the daemon owns the
// LLM worker subprocess + supervisor (timeout/RSS/queue/crash
// isolation). No Tauri-side LLM surface remains.
//
// Phase 2 Unit 6 — `chat_history` command shims deleted alongside
// the rest of Unit 6's batch. The renderer hits `/cli/chat/*` on
// k2-daemon directly.
pub mod updater;
/// The handover to K5 (brand k2); the same command names, empty, elsewhere.
#[cfg(k2_bridge_serve)]
pub mod k5_bridge;
#[cfg(not(k2_bridge_serve))]
#[path = "k5_bridge_off.rs"]
pub mod k5_bridge;
/// What came over from K2 (brand k5); the same command name, empty, elsewhere.
#[cfg(all(unix, k2_bridge_receive))]
pub mod k5_receive;
#[cfg(not(all(unix, k2_bridge_receive)))]
#[path = "k5_receive_off.rs"]
pub mod k5_receive;
// Linux deb/rpm/Arch: in-app download + SHA256SUMS verify + pkexec install
// + local daemon restart + relaunch (OS integration; SUMS logic in k2-core).
pub mod linux_pkg_update;
// Phase 2 Unit 5 — `claude_auth` command shims deleted. The renderer
// hits `/cli/claude-auth/*` on k2-daemon directly; no Tauri-side
// command surface for it remains. Scheduler ownership (the launchd
// plist `dev.k2.claude-auth.plist`) now lives in the
// daemon's `claude_auth_host` module so refresh keeps working when
// the Tauri app is closed.
pub mod agents;
pub mod format;
// Phase 2 Unit 1 — `companion` command shims deleted. The renderer
// hits `/cli/companion/*` on k2-daemon directly; no Tauri-side
// command surface for it remains.
//
// Phase 2 Unit 6 — `filesystem`, `chat_history`, `themes`,
// `skill_layers`, `review_checklist`, `project_config`, `whats_new`
// command shims deleted. The renderer hits `/cli/fs/*`, `/cli/chat/*`,
// `/cli/themes/*`, `/cli/skill-layers/*`, `/cli/review-checklist/*`,
// `/cli/project-config/*`, and `/cli/whats_new` on k2-daemon
// directly.
pub mod daemon;
pub mod linux_desktop;
pub mod permissions;
// Native voice: what the renderer asks, with or without the feature.
pub mod native_voice;
pub mod memory_watcher;
// Phase 2.1c Item 2 — workspace inbox badge count; forwards to the
// daemon's `/cli/inbox/count` (0.46.4).
pub mod inbox;
// Phase 2.1 wrap-up — generic worktree filesystem readers. Powers the
// worktree detail pane's Task tab (renders the worktree's CLAUDE.md);
// reusable for any future "show a file from inside a worktree" surface.
pub mod worktree;
// Phase 2.5b follow-up — the workspace settings "Skills" panel list;
// forwards to the daemon's `/cli/skills/list` (0.46.4).
pub mod skills;
// K2 Connect — cross-platform OS keychain bridge for remembered
// remote-host tokens (`k2_secret_{set,get,delete}`). macOS Keychain /
// Linux Secret Service / Windows Credential Manager via the `keyring`
// crate. Tokens NEVER touch connect-hosts.json.
pub mod secrets;
// K2 Connect — client address book persistence (`~/.k2/connect-hosts.json`,
// non-secret host list only). Tokens live in the keychain (see `secrets`).
pub mod connect_hosts;
// K2 Connect remote-files Phase 2 — read a LOCAL dropped file's bytes
// (base64) so the renderer can POST them to the remote daemon's
// `/cli/fs/upload-binary`. HOST-side exception (the file lives on the
// client's disk; the daemon may be remote).
pub mod local_download;
pub mod local_upload;
// Embedded Browser Tab (PRD prd-browser-pane-v1.md) — Rust-side child-
// webview lifecycle; renderer gets commands, never webview capabilities.
pub mod browser_webviews;
// Browser underlay on macOS (0.46.17): `browser_set_page_layers`, beside
// the legacy path behind the `browserLayering` client setting.
pub mod browser_page_layers;
// The pure underlay rules from K2's wry fork (shapes, owner, gesture
// latch), run in this crate's tests on any host.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../third_party/wry/src/wkwebview/underlay/logic.rs"]
mod wry_underlay_logic;
// Design mode picker (prd-browser-design-mode-v1 D-A11): guest script,
// design gate, parse + clamp of picks. Pure; driven by browser_webviews.
pub mod design_pick;
// Browser freeze-frame snapshots (engine capture + JPEG) for the pane above.
#[cfg(feature = "browser-pane")]
pub mod browser_snapshot;
// Remote Gmail OAuth — bind/wait on the desktop's 127.0.0.1 loopback so
// Google's redirect lands on the machine with a browser (not the daemon).
pub mod oauth_loopback;
// The one-use owner link (chat as owner): opened through a private redirect
// page so the link is never on a command line.
pub mod owner_link;

// Style System — macOS traffic-light inset for floating-chrome styles.
pub mod traffic_lights;
// Square style — macOS window corner radius. Non-mac is a no-op.
pub mod window_corners;
// Glass — the system's Reduce transparency (macOS; `None` elsewhere).
pub mod reduce_transparency;
// Cmd+L — BOOL from `makeFirstResponder:` on the invoking UI webview.
pub mod ui_webview_focus;

// 0.40.48 connection resilience — out-of-webview boot-status arbiter
// (`remote_boot_probe`, a fresh never-pooled socket that tiebreaks
// "host down" vs "webview pool poisoned") + the user-initiated
// `restart_app` escape hatch + `open_app_devtools`.
pub mod connection;

/// The K5 download and its checks (handover state 4a, brand k2); the same
/// command names, empty, elsewhere.
#[cfg(k2_bridge_serve)]
pub mod k5_download;
#[cfg(not(k2_bridge_serve))]
#[path = "k5_download_off.rs"]
pub mod k5_download;

/// K5's takeover of a K2 install (brand k5, macOS and Linux); the same
/// command names, empty, elsewhere.
#[cfg(all(unix, k2_bridge_receive))]
pub mod k5_takeover;
#[cfg(not(all(unix, k2_bridge_receive)))]
#[path = "k5_takeover_off.rs"]
pub mod k5_takeover;

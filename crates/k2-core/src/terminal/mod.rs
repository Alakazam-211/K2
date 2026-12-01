// Terminal backend — Alacritty-based terminal emulation with grid-based IPC.

mod alacritty_backend;
pub mod event_sink;
// The grid model moved to k2-term-grid (to be published as kessel-grid);
// re-exported so `k2_core::terminal::grid_types` keeps working.
pub use k2_term_grid::grid_types;
// Thin wrapper over k2_term_grid::reflow that adds K2's perf histogram.
pub mod reflow;
mod font_renderer;
// 0.34.0 Session Stream PTY reader (Phase 2) was retired in 0.39.0
// alongside the Kessel-T0 renderer. The Kessel `daemon_pty`
// module below is now the only daemon-side terminal type.

// Kessel daemon-hosted PTY + Term module (Phase A1 of the
// .k2/prds/alacritty-v2.md plan). Minimal: no LineMux, no byte
// broadcast, no ring, no APC. Uses alacritty's built-in
// EventLoop::spawn() rather than a custom reader.
pub mod daemon_pty;
// 0.46.20: who a write into a live session acts for.
pub mod write_floor;
// Sandbox P1 — SandboxBackend seam. Extracts the single backend-specific
// step of `daemon_pty::spawn` (build tty::Options + open PTY + capture PID)
// behind a trait so a future microVM backend can replace ONLY that step.
// `SandboxSpec::default() == Passthrough` keeps every existing path
// byte-identical.
pub mod sandbox;
// k2-ptyd backend (PRD prd-k2-ptyd-v1, S2): agent PTYs hosted by the
// separate k2-ptyd process so they can outlive the daemon. Behind the
// dev-only `K2_PTYD=1` switch in 0.46.2; off ⇒ the in-process path is
// untouched.
pub mod ptyd;
// Portable PATH split/join/prepend/merge (host separator: `:` / `;`).
// Lives in k2-client (the thin client enriches its PATH too).
pub use k2_client::path_env;
// PATH enrichment for daemon-spawned children (issue #15). Computes
// an augmented PATH (login-shell PATH ++ known install dirs ++
// inherited launchd PATH) so agent CLIs in ~/.local/bin, homebrew,
// nvm shims, etc. resolve by bare name instead of ENOENT. Lives in
// k2-client (shared with the thin client's login-shell PATH probe).
pub use k2_client::login_path;
// Install one of claude / codex / grok / gemini when a launcher asks
// and the basename is missing from the spawn PATH. The HTTP handler
// passes the fixed command table; tests pass a local script.
pub mod ensure_cli;
// Read-only twin of ensure_cli: which of those CLIs are installed, their
// `--version` (short timeout, cached) and whether agents launch that file.
pub mod cli_status;
// Test-time agent spawn guard: `K2_TEST_AGENT_SHIM_DIR` shim-only
// resolution + temp-HOME belt so `cargo test` can never exec the real
// `claude` (which opened a browser OAuth login under a temp HOME).
pub mod agent_spawn_guard;
// Codex 0.155+ shares one detached app-server per CODEX_HOME; tool
// commands under it inherit the FIRST session's K2 passport. Add
// `--no-daemon` to Codex TUI launches when the binary supports it.
pub mod codex_no_daemon;
pub mod codex_version;
// Owner switch `agentProcessNames` (off by default): launch an agent's
// Claude Code through a hard link named after the agent, so Activity
// Monitor shows the agent, not the version file's name.
pub mod agent_process_name;
// Windows CreateProcess PATHEXT / .cmd wrap (npm `claude.cmd`).
pub mod win_cmd;
// `k2 terminal spawn --command "<command line>"` (0.46.18): a command line
// runs in the login shell (`-lc`); one word starts as given.
pub mod command_line;
// UTF-8 locale defaulting for spawned children (launchd/systemd give
// the daemon NO LANG/LC_*; locale-less `pbcopy` MacRoman-mangles
// TUI-driven copies while the screen looks fine).
pub mod locale_env;
// Kessel grid snapshot + delta wire types + serializers
// (Phase A2). Shared between the daemon's WS endpoint (A3) and
// the Tauri thin client (A5). Generic over `EventListener` so
// it's usable with any Term variant. Lives in k2-term-grid (to be
// published as kessel-grid); re-exported at the old path.
pub use k2_term_grid::grid_snapshot;
// "k1" — Kessel wire format v1: compact fixed-layout binary encoding
// of the grid_snapshot types, opt-in per grid-WS connection (`&proto=k1`).
// JSON stays the default. The byte layout is documented ONCE in
// k2_term_wire::k1's doc comment (to be published as kessel-wire) and
// mirrored by the TS decoder (`src/renderer/kessel-term/gridWire.ts`).
// Re-exported at the old path.
pub use k2_term_wire::k1 as grid_wire;
// Grow-then-shrink settle watcher (2026-04-22). Every Session Stream
// spawn opens the PTY at an artificially large rows value; this
// module owns the "has the initial paint settled?" decision that
// drives the follow-up SIGWINCH shrink.
pub mod grow_settle;
// `bitmap_renderer` was deleted in 0.33.x. The DOM/grid broadcast
// protocol that shipped in 0.32.13 retired bitmap rendering; the
// module's 414 lines were dead code for a full release.

pub use alacritty_backend::TerminalManager;
pub use event_sink::TerminalEventSink;

pub use daemon_pty::{
    AlacEvent, DaemonEventListener, DaemonPtyConfig, DaemonPtySession,
    LabelSource, ScanRow, SubscriberViewport, ViewerRegistration, VisibleRow, RESIZE_DEBOUNCE_MS,
    SCROLLBACK_CAP,
};

pub use sandbox::{
    build_worker_request, FailClosed, Microvm, Passthrough, SandboxBackend,
    SandboxSpec, ShellSpec, SpawnRequest, SpawnedChild, VmCaps,
    WorkerMirror, WorkerRequest, WORKER_PROGRAM,
};

/// Re-export alacritty's `Dimensions` trait so daemon + Tauri
/// consumers can call `term.columns()` / `term.screen_lines()`
/// without a direct `alacritty_terminal` dependency.
pub use alacritty_terminal::grid::Dimensions;

pub use grid_snapshot::{
    build_emit, cell_to_run, drain_damage, encode_row_runs, resolve_color,
    snapshot_term, CellRun, CursorSnapshot, DamagedRow, EmitDecision,
    EmitState, TermGridDelta, TermGridSnapshot,
};

use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};

/// Process-wide singleton TerminalManager. Mirrors the `db::shared()`
/// pattern so any module — src-tauri's AppState, core's companion,
/// the future daemon — gets the same handle and therefore the same
/// live HashMap of terminal instances.
static SHARED: OnceLock<Arc<Mutex<TerminalManager>>> = OnceLock::new();

/// Return (and lazy-initialize) the shared TerminalManager. Callers
/// clone the Arc freely; the Mutex serializes writes to the inner
/// HashMap. Previous design had AppState own a `Mutex<TerminalManager>`
/// directly, which meant agent_hooks and companion needed AppState
/// access to spawn or inspect terminals — a strong coupling that
/// blocked moving those modules into k2-core. Now everyone shares
/// this singleton.
pub fn shared() -> Arc<Mutex<TerminalManager>> {
    SHARED
        .get_or_init(|| Arc::new(Mutex::new(TerminalManager::new())))
        .clone()
}

// ── Shared utilities ───────────────────────────────────────────────────────

/// Ignore SIGPIPE at process startup (body in `k2_client::process`).
#[cfg(unix)]
pub use k2_client::process::ignore_sigpipe;

/// Expand tilde in a path and ensure the directory exists.
pub fn resolve_cwd(cwd: &str) -> String {
    let home = crate::paths::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/"));
    let resolved = if cwd == "~" {
        home.to_string_lossy().to_string()
    } else if cwd.starts_with("~/") {
        cwd.replacen("~", &home.to_string_lossy(), 1)
    } else {
        cwd.to_string()
    };

    if std::path::Path::new(&resolved).exists() {
        resolved
    } else {
        log_debug!("[terminal] WARNING: CWD '{}' does not exist, falling back to home", resolved);
        home.to_string_lossy().to_string()
    }
}

/// Detect the user's default shell.
///
/// Unix: `$SHELL` if it exists on disk, else zsh/bash/sh fallbacks.
/// Windows: `%COMSPEC%` (usually `cmd.exe`), else `pwsh` / `powershell`
/// if resolvable on PATH, else `cmd.exe`.
pub fn detect_shell() -> String {
    #[cfg(windows)]
    {
        if let Ok(comspec) = std::env::var("COMSPEC") {
            if std::path::Path::new(&comspec).exists() {
                return comspec;
            }
        }
        // Prefer PowerShell 7+, then Windows PowerShell, then cmd.
        for candidate in ["pwsh.exe", "pwsh", "powershell.exe", "powershell"] {
            if which_on_path(candidate).is_some() {
                return candidate.to_string();
            }
        }
        "cmd.exe".to_string()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| std::path::Path::new(s).exists())
            .unwrap_or_else(|| {
                for sh in &["/bin/zsh", "/bin/bash", "/bin/sh"] {
                    if std::path::Path::new(sh).exists() {
                        return sh.to_string();
                    }
                }
                "/bin/sh".to_string()
            })
    }
}

/// True when `name` resolves as an existing file via a PATH search
/// (no PATHEXT expansion — callers pass an extension when needed).
#[cfg(windows)]
fn which_on_path(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH").or_else(|| std::env::var_os("Path"))?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

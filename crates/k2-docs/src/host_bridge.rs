//! Host callbacks from `k2-docs` into `k2-daemon`.
//!
//! `k2-daemon` installs its concrete implementation once via [`install`].
//! Standalone `k2-docs` unit tests run against [`DefaultDocsHost`], which
//! needs no daemon runtime.

use std::sync::OnceLock;
use std::time::Duration;

use crate::events::DocsEvent;

/// Sender identity for Chatter bounce/free-now notes (`docs/claims.rs`).
pub enum ChatterSender<'a> {
    Person { key: &'a str, display: &'a str },
    Caller { from: &'a str, identity: &'a str },
    Server,
}

/// Daemon runtime hooks used by `k2-docs`.
pub trait DocsHost: Send + Sync + 'static {
    /// Embedded release `k2-export` binary and its SHA-256 hex digest (from
    /// `k2-daemon/build.rs`, or the macOS Mach-O `__K2EMBED,__payload` section
    /// when present; returns `Err(reason)` if the section is corrupt).
    fn export_embed(&self) -> Result<Option<(&'static [u8], &'static str)>, String> {
        Ok(None)
    }

    /// Forward a docs/board event onto the daemon's session event bus.
    fn emit_event(&self, _event: DocsEvent) {}

    /// Notify the daemon's FS change bus that these absolute paths changed.
    fn emit_fs_changed(&self, _paths: Vec<String>) {}

    /// Start the daemon's `FsChanged` -> `docs::watch` listener thread.
    fn spawn_fs_changed_listener(&self) {}

    /// Current agent turn id for `session_id` (from `activity_store`).
    fn session_turn(&self, _session_id: &str) -> Option<String> {
        None
    }

    /// Record a bounce/free-now note in Chatter.
    fn record_inject_chatter(
        &self,
        _to: &str,
        _sender: ChatterSender<'_>,
        _text: &str,
        _via: &str,
        _summary: Option<&str>,
    ) {
    }

    /// Deliver a live server note to an agent workspace. Returns `Ok(())` on
    /// live delivery, or `Err(reason)` if the caller should fall back to
    /// Chatter only.
    fn deliver_server_note(
        &self,
        _to: &str,
        _text: &str,
        _timeout: Duration,
        _via: &str,
    ) -> Result<(), Option<String>> {
        Err(Some("no daemon host".into()))
    }

    /// Post a system notice line on a workspace's Thread.
    fn post_workspace_note(
        &self,
        _workspace: &str,
        _line: &str,
        _via: &str,
        _notice: k2_core::overlay::SystemNotice,
    ) -> Result<(), String> {
        Ok(())
    }
}

struct DefaultDocsHost;

impl DocsHost for DefaultDocsHost {}

static DEFAULT_HOST: DefaultDocsHost = DefaultDocsHost;
static INSTALLED_HOST: OnceLock<&'static dyn DocsHost> = OnceLock::new();

/// Install the process-wide daemon host implementation. Idempotent: the first
/// caller wins.
pub fn install(host: &'static dyn DocsHost) {
    let _ = INSTALLED_HOST.set(host);
}

/// Active host implementation (`DefaultDocsHost` when running standalone unit
/// tests outside `k2-daemon`).
pub fn host() -> &'static dyn DocsHost {
    INSTALLED_HOST.get().copied().unwrap_or(&DEFAULT_HOST)
}

//! Acting on `namesStatus: "none"` (multi-zone step A8).
//!
//! The control plane says, in the relay-list answer, that this box has no
//! names any more ([`super::names::BoxNames::Revoked`]). With the names
//! switch on for the box ([`super::names::mode_for`]; a box whose names
//! came from a partner zone keeps it on after the release), the box stops
//! serving them:
//! - the tunnel stops ([`STOP_REASON`]), and the spawn gate refuses every
//!   start while the state lasts, at boot too ([`BLOCKED`]);
//! - the cert renewer asks for no certificate;
//! - status says so (`names_released`), and the owner gets one card that
//!   offers to unpair the box ([`Hooks::released`]).
//!
//! Nothing is deleted: `tunnel.json`, the token, the key and the cert stay.
//! The box never unpairs by itself, and nothing keeps serving a released
//! name. A later `ok` (another `namesVersion`) brings the names back: the
//! card goes and the tunnel starts again when the owner wants it
//! ([`Hooks::resumed`]). With the switch off or in shadow, the state is
//! only recorded, as before.
//!
//! The relay-list fetch is the only way in: a `none` counts only on a 200
//! from the control plane, with another version ([`super::names::apply`]).
//! A 401 stays the separate hard stop of the fetch.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::config::TunnelConfig;
use super::connector;
use super::names::{self, BoxNames, Mode};

/// The connector's stop reason when the names are released.
pub const STOP_REASON: &str = "no_names: the provider released this server's names";

/// Why a start is refused while the names are released.
pub const BLOCKED: &str = "this server's provider released its names, so its tunnel stays \
     stopped and serves nothing. Nothing was deleted: if the names come back, it starts \
     again by itself. To leave for good, unpair this server in Settings → Network → Server handle";

/// Whether the box acts on released names now: the held state is
/// `none` and the names switch is on for `cfg`. Loads the stored names
/// for `cfg`'s token first, so the answer holds from the daemon's start.
pub fn released(cfg: &TunnelConfig) -> bool {
    names::sync(cfg);
    matches!(names::state(), Some(BoxNames::Revoked { .. })) && names::mode_for(cfg) == Mode::On
}

/// What the daemon does around a release: the owner's card, and the
/// start again. Set once at daemon start ([`set_hooks`]).
pub struct Hooks {
    /// The names are released. Called after every relay-list answer while
    /// they are (the card is raised once and raised again when it
    /// expired), so it must be idempotent.
    pub released: Box<dyn Fn() + Send + Sync>,
    /// The names came back. `start`: the owner wants the tunnel running
    /// (it was running when the names went, or it starts by itself).
    pub resumed: Box<dyn Fn(bool) + Send + Sync>,
}

static HOOKS: Mutex<Option<Arc<Hooks>>> = Mutex::new(None);

/// Install the daemon's [`Hooks`] (a later call replaces them).
pub fn set_hooks(hooks: Hooks) {
    *HOOKS.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(hooks));
}

fn hooks() -> Option<Arc<Hooks>> {
    HOOKS.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// The tunnel was running when the names were released, so it starts
/// again when they come back even without auto-start.
static STOPPED_HERE: AtomicBool = AtomicBool::new(false);

/// What [`after_refresh`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing released, before or now.
    Nothing,
    /// The names are released: the tunnel is stopped (`stopped`: it was
    /// running until now).
    Released { stopped: bool },
    /// The names came back (`start`: the tunnel is asked to start again).
    Resumed { start: bool },
}

/// Act on the names after a relay-list answer was applied. `was`:
/// [`released`] before the answer.
pub(crate) fn after_refresh(cfg: &TunnelConfig, was: bool) -> Step {
    if released(cfg) {
        let stopped = connector::running_config().is_some();
        if stopped {
            STOPPED_HERE.store(true, Ordering::SeqCst);
            if let Err(e) = connector::stop(STOP_REASON) {
                crate::log_debug!("[tunnel/names] WARN: stop for released names: {e}");
            }
        }
        if !was || stopped {
            crate::log_debug!(
                "[tunnel/names] the provider released this server's names: the tunnel is \
                 stopped and stays stopped; tunnel.json, the token and the cert are kept"
            );
        }
        if let Some(h) = hooks() {
            (h.released)();
        }
        return Step::Released { stopped };
    }
    if !was {
        return Step::Nothing;
    }
    let ran = STOPPED_HERE.swap(false, Ordering::SeqCst);
    let start = cfg.enabled && (cfg.auto_start || ran);
    crate::log_debug!(
        "[tunnel/names] this server's names are back{}",
        if start { "; starting the tunnel again" } else { "" }
    );
    if let Some(h) = hooks() {
        (h.resumed)(start);
    }
    Step::Resumed { start }
}

/// Forget [`STOPPED_HERE`] and the hooks (tests).
#[cfg(any(test, feature = "test-util"))]
pub fn reset_for_test() {
    STOPPED_HERE.store(false, Ordering::SeqCst);
    *HOOKS.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// [`after_refresh`] for tests in other crates.
#[cfg(any(test, feature = "test-util"))]
pub fn after_refresh_for_test(cfg: &TunnelConfig, was: bool) -> Step {
    after_refresh(cfg, was)
}

#[cfg(test)]
#[path = "names_release_tests.rs"]
mod tests;

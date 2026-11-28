//! Helper first (0.46.19, the Kessel Steward's condition for the
//! hosted-claim marker): on a server with a hosted-claim marker, a daemon
//! update brings the root helper to the target version before the daemon
//! is swapped, so a claim made right after the hop finds a helper that can
//! remove the marker. No marker: nothing here does anything.
//!
//! - [`before_stage`]: the download stage, before the job is `staged`; a
//!   helper that can't get there fails the job.
//! - [`at_apply`]: `prepare_apply`, before the swap; the helper must still
//!   be at the target (409 `root_helper_first` if not).

use crate::cli_response::CliResponse;

/// Bring the helper to `target` first on a marked box
/// ([`crate::root_helper::heal::before_daemon_update_live`]).
pub fn before_stage(target: &str) -> Result<(), String> {
    crate::root_helper::heal::before_daemon_update_live(target)
}

/// On a marked box (Linux), the helper is at `target` or newer now, or the
/// apply is refused.
pub fn at_apply(target: &str) -> Result<(), CliResponse> {
    if !(cfg!(target_os = "linux") && crate::first_owner_claim::marker_present()) {
        return Ok(());
    }
    crate::root_helper::invalidate();
    let st = crate::root_helper::state();
    if crate::root_helper::heal::helper_at_least(&st, target) {
        return Ok(());
    }
    let why = format!("it is v{} now", st.version.as_deref().unwrap_or("?"));
    Err(CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: serde_json::json!({
            "error": crate::root_helper::heal::helper_first_refusal(target, &why),
            "code": "root_helper_first",
        })
        .to_string(),
    })
}

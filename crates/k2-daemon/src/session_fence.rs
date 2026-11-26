//! Whether a session started fenced (prd-k5-admin-agent-v3 C-3.4, VL2-23).
//!
//! The folder fence applies to sessions started after it is on; a running
//! session keeps what it started with. So "the workspace's fence is on"
//! doesn't say the session itself is fenced. This records, per session,
//! what the spawn gave it (`SessionIsolation::fence`), when the spawn
//! decides it.
//!
//! Fail closed: a session with no record (one an older daemon started, or
//! one adopted from k2-ptyd after a restart) reads as not started fenced.
//! The K5 Admin Agent's checks then refuse it until a new session starts.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_core::session::SessionId;

static STARTED_FENCED: Mutex<Option<HashMap<SessionId, bool>>> = Mutex::new(None);

/// Record what the spawn gave session `id`.
pub fn record(id: SessionId, fenced: bool) {
    let mut g = STARTED_FENCED.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(id, fenced);
}

/// Did session `id` start fenced? `false` when nothing was recorded.
pub fn started_fenced(id: &SessionId) -> bool {
    let g = STARTED_FENCED.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).copied()).unwrap_or(false)
}

/// The session ended (`v2_session_map::unregister`).
pub fn forget(id: &SessionId) {
    let mut g = STARTED_FENCED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = g.as_mut() {
        m.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_reads_as_it_was_started_and_unknown_is_unfenced() {
        let a = SessionId::new();
        let b = SessionId::new();
        assert!(!started_fenced(&a), "no record: not fenced");
        record(a, true);
        record(b, false);
        assert!(started_fenced(&a));
        assert!(!started_fenced(&b));
        forget(&a);
        assert!(!started_fenced(&a), "gone: not fenced");
    }
}

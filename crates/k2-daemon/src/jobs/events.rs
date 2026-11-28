//! `jobs_changed` on the session-event bus (prd-heartbeat-when-v1 §4.5).
//!
//! A refetch nudge, no row data: `{workspacePath, projectId}` of the
//! workspace whose jobs changed, or both empty for every workspace
//! (`pause --all` / `resume --all`). Coalesced per workspace: the first
//! change in a quiet window goes out at once; later changes inside the
//! window fold into ONE trailing frame at the window's end, so the last
//! change is never lost (the `HEARTBEAT_COALESCE` pattern, AH31).
//!
//! Emit sites: the job routes (add, edit, enable/disable, pause/resume,
//! remove) and the runner (a run starting and ending, a skipped slot).
//! Callers are blocking threads (route handlers on `spawn_blocking`, run
//! supervisors), so the trailing frame waits on a plain thread.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::session_events::{self, SessionEvent};

/// At most one `jobs_changed` per workspace per this.
pub const JOBS_COALESCE: Duration = Duration::from_millis(250);

/// What [`Coalescer::offer`] says to do with one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// Send a frame now.
    SendNow,
    /// Send one trailing frame at this instant (the caller arms it).
    Trailing(Instant),
    /// A trailing frame is already armed; it covers this change.
    Folded,
}

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    last_sent: Option<Instant>,
    trailing: bool,
}

/// Per-key coalescing state (pure: the clock is passed in, so tests drive it).
#[derive(Debug, Default)]
pub struct Coalescer {
    window: Duration,
    slots: HashMap<String, Slot>,
}

impl Coalescer {
    pub fn new(window: Duration) -> Coalescer {
        Coalescer { window, slots: HashMap::new() }
    }

    /// One change for `key` at `now`.
    pub fn offer(&mut self, key: &str, now: Instant) -> Offer {
        let window = self.window;
        let slot = self.slots.entry(key.to_string()).or_default();
        if slot.trailing {
            return Offer::Folded;
        }
        match slot.last_sent {
            Some(t) if now.duration_since(t) < window => {
                slot.trailing = true;
                Offer::Trailing(t + window)
            }
            _ => {
                slot.last_sent = Some(now);
                Offer::SendNow
            }
        }
    }

    /// The trailing frame for `key` went out at `now`.
    pub fn trailing_sent(&mut self, key: &str, now: Instant) {
        let slot = self.slots.entry(key.to_string()).or_default();
        slot.trailing = false;
        slot.last_sent = Some(now);
    }
}

static COALESCER: Mutex<Option<Coalescer>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Coalescer) -> R) -> R {
    let mut g = COALESCER.lock();
    f(g.get_or_insert_with(|| Coalescer::new(JOBS_COALESCE)))
}

/// The one frame: a workspace's folder and id, nothing else. No job name,
/// command or log text ever rides it (Steward, 0.46.19): a client that
/// wants to know what changed refetches through the redacted routes.
pub fn frame(workspace_id: &str, workspace_path: &str) -> SessionEvent {
    SessionEvent::JobsChanged { workspace_path: workspace_path.to_string(), project_id: workspace_id.to_string() }
}

fn send(workspace_id: &str) {
    let path = if workspace_id.is_empty() { String::new() } else { crate::vault::workspace_path(workspace_id).unwrap_or_default() };
    let _ = session_events::emit(frame(workspace_id, &path));
}

/// A workspace's jobs changed (`""` = every workspace's).
pub fn changed(workspace_id: &str) {
    let now = Instant::now();
    match with(|c| c.offer(workspace_id, now)) {
        Offer::SendNow => send(workspace_id),
        Offer::Folded => {}
        Offer::Trailing(at) => {
            let ws = workspace_id.to_string();
            let spawned = std::thread::Builder::new().name("k2-jobs-changed".into()).spawn(move || {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                with(|c| c.trailing_sent(&ws, Instant::now()));
                send(&ws);
            });
            if spawned.is_err() {
                // No thread: send now rather than lose the change.
                with(|c| c.trailing_sent(workspace_id, now));
                send(workspace_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steward (0.46.19): the frame is ids only; no log text, command or
    /// job name has a field to ride in.
    #[test]
    fn the_frame_carries_no_job_text() {
        let v = serde_json::to_value(frame("ws-1", "/x/ws")).expect("json");
        let keys: Vec<&str> = v.as_object().expect("object").keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 3, "{v}");
        for k in ["kind", "workspacePath", "projectId"] {
            assert!(keys.contains(&k), "{k}: {v}");
        }
        assert_eq!(v, serde_json::json!({"kind": "jobs_changed", "workspacePath": "/x/ws", "projectId": "ws-1"}));
    }

    /// Five changes in 100 ms → one frame now and one trailing frame at the
    /// window's end; a change after a quiet window goes out at once.
    #[test]
    fn five_changes_in_100ms_are_one_frame_and_a_trailing_one() {
        let mut c = Coalescer::new(JOBS_COALESCE);
        let t0 = Instant::now();
        let offers: Vec<Offer> = (0..5).map(|i| c.offer("ws-1", t0 + Duration::from_millis(i * 25))).collect();
        assert_eq!(offers[0], Offer::SendNow);
        assert_eq!(offers[1], Offer::Trailing(t0 + JOBS_COALESCE), "the second change arms the trailing frame");
        assert_eq!(&offers[2..], &[Offer::Folded, Offer::Folded, Offer::Folded], "the rest ride it");
        let frames = offers.iter().filter(|o| !matches!(o, Offer::Folded)).count();
        assert_eq!(frames, 2, "{offers:?}");

        // Another workspace is its own window.
        assert_eq!(c.offer("ws-2", t0 + Duration::from_millis(50)), Offer::SendNow);
        // Every-workspace changes (`""`) too.
        assert_eq!(c.offer("", t0 + Duration::from_millis(60)), Offer::SendNow);

        // The trailing frame goes; a change right after it waits a window.
        let sent = t0 + JOBS_COALESCE;
        c.trailing_sent("ws-1", sent);
        assert_eq!(c.offer("ws-1", sent + Duration::from_millis(10)), Offer::Trailing(sent + JOBS_COALESCE));
        c.trailing_sent("ws-1", sent + JOBS_COALESCE);
        // A quiet window later: at once.
        assert_eq!(c.offer("ws-1", sent + JOBS_COALESCE * 3), Offer::SendNow);
    }
}

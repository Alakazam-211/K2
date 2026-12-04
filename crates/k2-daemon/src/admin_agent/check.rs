//! The owner check for the K5 Admin Agent switches (C-9, C-10.7, C-10.8).
//!
//! - Bound to the direction and the target: `admin-agent` with
//!   `<workspace id>:on` (the ticks as sent ride the binding) or
//!   `<workspace id>:off`; `admin-agents` with `beta-on` or `beta-off`. A
//!   token for `off` can't turn anything on (C-9.1).
//! - Never the `terminal` method (C-9.2): `presence::methods` offers it to
//!   no admin-agent step.
//! - An Owner login proves itself with its own password (C-9.3).
//! - Turning on is throttled before the prompt: one prompt in flight per
//!   server, at most [`ON_LIMIT`] a minute (C-9.4). Turning off never is,
//!   and never waits on anything (C-10.8).

use std::time::{Duration, Instant};

use k2_core::admin_agent::{self as core, codes};
use k2_vault::VaultError;

/// Turn-on prompts allowed in [`ON_WINDOW_SECS`].
pub const ON_LIMIT: usize = 3;
pub const ON_WINDOW_SECS: u64 = 60;

/// The server switch's bindings.
pub const BETA_ON: &str = "beta-on";
pub const BETA_OFF: &str = "beta-off";

/// Recent turn-on prompts, and whether one is in flight.
#[derive(Debug, Default)]
pub struct Throttle {
    in_flight: bool,
    recent: Vec<Instant>,
}

impl Throttle {
    /// Take a turn-on slot at `now`, or refuse.
    pub fn take(&mut self, now: Instant) -> Result<(), VaultError> {
        if self.in_flight {
            return Err(VaultError::new(
                "admin_agent_prompt_in_flight",
                429,
                "a check to turn on an admin agent is already showing: answer it first",
            ));
        }
        self.recent.retain(|t| now.duration_since(*t) < Duration::from_secs(ON_WINDOW_SECS));
        if self.recent.len() >= ON_LIMIT {
            return Err(VaultError::new(
                "rate_limited",
                429,
                "this computer was asked to turn on an admin agent several times in the last minute: wait a minute and try again. Agents: don't retry; tell your owner.",
            ));
        }
        self.recent.push(now);
        self.in_flight = true;
        Ok(())
    }

    /// The prompt was answered (or failed).
    pub fn done(&mut self) {
        self.in_flight = false;
    }
}

fn with_throttle<R>(f: impl FnOnce(&mut Throttle) -> R) -> R {
    #[cfg(test)]
    {
        thread_local! {
            static T: std::cell::RefCell<Throttle> = std::cell::RefCell::new(Throttle::default());
        }
        T.with(|t| f(&mut t.borrow_mut()))
    }
    #[cfg(not(test))]
    {
        use std::sync::{Mutex, OnceLock};
        static T: OnceLock<Mutex<Throttle>> = OnceLock::new();
        let mut g = T.get_or_init(|| Mutex::new(Throttle::default())).lock().unwrap_or_else(|p| p.into_inner());
        f(&mut g)
    }
}

/// One turn-on prompt's slot; released when dropped.
pub struct OnSlot(());

impl Drop for OnSlot {
    fn drop(&mut self) {
        with_throttle(Throttle::done);
    }
}

/// Take a turn-on slot (C-9.4).
pub fn on_slot() -> Result<OnSlot, VaultError> {
    with_throttle(|t| t.take(Instant::now()))?;
    Ok(OnSlot(()))
}

/// Tests: fill this thread's throttle as if `n` prompts just showed.
#[cfg(test)]
pub(crate) fn exhaust_for_tests() {
    with_throttle(|t| {
        let now = Instant::now();
        t.recent = vec![now; ON_LIMIT];
        t.in_flight = true;
    });
}

/// Tests: an empty throttle on this thread.
#[cfg(test)]
pub(crate) fn reset_for_tests() {
    with_throttle(|t| *t = Throttle::default());
}

/// Is this binding a turn-off (never throttled, never blocked)?
pub fn is_off(binding: &str) -> bool {
    binding == BETA_OFF || binding.split(':').nth(1) == Some("off")
}

/// The binding for one agent's switch: `<id>:off`, or `<id>:on` with the
/// ticks (sorted, comma-joined) as `<id>:on:<a,b>`.
pub fn agent_binding(ws_id: &str, on: bool, ticks: &[String]) -> String {
    if !on {
        return format!("{ws_id}:off");
    }
    let mut t: Vec<&str> = ticks.iter().map(String::as_str).collect();
    t.sort_unstable();
    t.dedup();
    if t.is_empty() {
        format!("{ws_id}:on")
    } else {
        format!("{ws_id}:on:{}", t.join(","))
    }
}

fn bad(m: &str) -> VaultError {
    VaultError::new("bad_secret_id", 400, m.to_string())
}

/// The daemon's own form of an `admin-agent` step's `secretId`, checked: a
/// live workspace's id, the direction, and on `on` only ticks the Owner
/// may tick (C-9.1). Its own validator: never a free-form string.
pub fn check_agent_binding(sid: &str) -> Result<String, VaultError> {
    const SHAPE: &str = "secretId is <workspace id>:on, <workspace id>:on:<item,item> or <workspace id>:off";
    let mut parts = sid.trim().splitn(3, ':');
    let (id, dir, ticks) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
    if uuid::Uuid::parse_str(id).is_err() {
        return Err(bad(SHAPE));
    }
    let live = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT 1 FROM projects WHERE id = ?1", [id], |_| Ok(())).is_ok()
    };
    if !live {
        return Err(bad("secretId names no workspace on this server"));
    }
    match (dir, ticks) {
        ("off", None) => Ok(agent_binding(id, false, &[])),
        ("on", None) => Ok(agent_binding(id, true, &[])),
        ("on", Some(t)) => {
            let t: Vec<String> = t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            if let Some(x) = t.iter().find(|x| !core::tickable(x)) {
                return Err(VaultError::new(codes::TICK_NOT_CLEARED, 400, format!("{x} can't be ticked for direct action on this server")));
            }
            Ok(agent_binding(id, true, &t))
        }
        _ => Err(bad(SHAPE)),
    }
}

/// The daemon's own form of an `admin-agents` step's `secretId`.
pub fn check_beta_binding(sid: &str) -> Result<String, VaultError> {
    match sid.trim() {
        BETA_ON => Ok(BETA_ON.to_string()),
        BETA_OFF => Ok(BETA_OFF.to_string()),
        // C-16: the Owner's setup step for the server's Kessel (both
        // switches on, one check).
        super::setup::SETUP_BINDING => Ok(super::setup::SETUP_BINDING.to_string()),
        _ => Err(bad("secretId is beta-on, beta-off or setup:kessel")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_on_is_one_in_flight_and_three_a_minute() {
        let mut t = Throttle::default();
        let now = Instant::now();
        t.take(now).expect("first");
        assert_eq!(t.take(now).expect_err("in flight").code, "admin_agent_prompt_in_flight");
        t.done();
        t.take(now).expect("second");
        t.done();
        t.take(now).expect("third");
        t.done();
        assert_eq!(t.take(now).expect_err("fourth").code, "rate_limited");
        t.take(now + Duration::from_secs(ON_WINDOW_SECS + 1)).expect("a minute later");
    }

    #[test]
    fn off_bindings_are_off_and_on_bindings_are_not() {
        assert!(is_off(BETA_OFF));
        assert!(is_off("7c9e6679-7425-40de-944b-e07fc1f90ae7:off"));
        assert!(!is_off(BETA_ON));
        assert!(!is_off("7c9e6679-7425-40de-944b-e07fc1f90ae7:on"));
        assert!(!is_off("7c9e6679-7425-40de-944b-e07fc1f90ae7:on:off"));
    }

    #[test]
    fn the_on_binding_carries_the_ticks_sorted() {
        let id = "7c9e6679-7425-40de-944b-e07fc1f90ae7";
        assert_eq!(agent_binding(id, true, &["b".into(), "a".into(), "a".into()]), format!("{id}:on:a,b"));
        assert_eq!(agent_binding(id, true, &[]), format!("{id}:on"));
        assert_eq!(agent_binding(id, false, &["a".into()]), format!("{id}:off"));
    }
}

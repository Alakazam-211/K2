//! Who a write into a live session acts for (0.46.20).
//!
//! The daemon names the login a request runs for when that login is below
//! Admin (a Member or a Voice & Chat login), and every write into a live
//! session ([`super::daemon_pty::DaemonPtySession::write`], a legacy
//! terminal's write) asks [`may_write`] first. With no login named (the
//! owner token, an Owner or Admin login, an agent, the daemon's own work)
//! every write goes through as before. With one, only where the daemon's
//! check (registered with [`set_check`]) allows: its own sessions and agent
//! sessions, never a shell someone else opened. No check registered while
//! a login is named: refused.
//!
//! The login lives in a per-request cell on the request's task
//! ([`scope`], [`set_request`]) and, on a blocking thread, in a
//! thread-local ([`with_acting`]); the daemon carries it into the blocking
//! work a request starts.
//!
//! **Threads (k2-daemon) that write into a session after the request.** A
//! `tokio::spawn` or std thread doesn't carry the login by itself. Where a
//! request chooses the target or the text, the login is taken at the
//! request and handed over explicitly:
//! - Thread delivery lane (`overlay_routes::ThreadDeliveryJob`, stored with
//!   the job so a retry and a boot replay keep it) and project chat to the
//!   point of contact (`project_group_routes::PocJob`, the same).
//! - Template hello (`template_hello::send`), the chat rename notice
//!   (`chat_routes`), the follow-up Enter after `/cli/terminal/write`
//!   (`terminal_routes::handle_write`): `rt::carry_acting`.
//! - An awareness signal for an offline session (`providers::DaemonWakeProvider`):
//!   a login below Admin's is never queued to be typed in later.
//!
//! The rest are started by the system, and a login below Admin chooses
//! neither their target nor their text (Admin-only routes, API keys,
//! agents' own passports, timers, outside senders): hire launch and brief,
//! first run, post-spawn prompts (`workspace_sessions_routes`,
//! `sidecar_routes`, `v1_host_sessions`), `sidecar_worktree::tell`, compute
//! done, pinned wait and admin notes, CI messages, clone proposals,
//! approval and permission turns, App alerts, docs claims, source and mail
//! wakes, Sew hub, Postal, heartbeats and their triage, the watchdog's
//! Ctrl-C, and the Org Chart night pass.

use std::cell::RefCell;
use std::future::Future;
use std::sync::OnceLock;

use crate::session::SessionId;

/// May login `user` write into session `id` (running `program`)?
pub type Check = fn(user: &str, id: &SessionId, program: Option<&str>) -> bool;

static CHECK: OnceLock<Check> = OnceLock::new();

tokio::task_local! {
    static REQUEST: RefCell<Option<String>>;
    /// The credential this request carries ([`set_credential`]).
    static CREDENTIAL: RefCell<Option<String>>;
}

thread_local! {
    static THREAD: RefCell<Option<String>> = const { RefCell::new(None) };
    static THREAD_CREDENTIAL: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Keep the credential this request carries, so work it starts can say who
/// asked (an agent start's record). Memory only. Outside a [`scope`], a
/// no-op.
pub fn set_credential(token: Option<String>) {
    let _ = CREDENTIAL.try_with(|c| *c.borrow_mut() = token);
}

/// The credential of the request the current work belongs to.
pub fn credential() -> Option<String> {
    THREAD_CREDENTIAL.with(|c| c.borrow().clone()).or_else(|| CREDENTIAL.try_with(|c| c.borrow().clone()).ok().flatten())
}

/// Run `f` on this thread for the request that carried `token`; the thread's
/// previous value comes back after.
pub fn with_credential<R>(token: Option<String>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            THREAD_CREDENTIAL.with(|c| *c.borrow_mut() = prev);
        }
    }
    let _restore = Restore(THREAD_CREDENTIAL.with(|c| c.replace(token)));
    f()
}

/// Register the daemon's check (once; later calls are ignored).
pub fn set_check(check: Check) {
    let _ = CHECK.set(check);
}

/// Run `fut` (one request) with its own cell for the login it acts for.
pub async fn scope<F: Future>(fut: F) -> F::Output {
    CREDENTIAL.scope(RefCell::new(None), REQUEST.scope(RefCell::new(None), fut)).await
}

/// Name the login this request acts for (`None`: not one below Admin).
/// Outside a [`scope`], a no-op.
pub fn set_request(login: Option<String>) {
    let _ = REQUEST.try_with(|c| *c.borrow_mut() = login);
}

/// Run `f` on this thread acting for `login` (blocking work a request
/// started); the thread's previous value comes back after.
pub fn with_acting<R>(login: Option<String>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            THREAD.with(|c| *c.borrow_mut() = prev);
        }
    }
    let prev = THREAD.with(|c| c.replace(login));
    let _restore = Restore(prev);
    f()
}

/// The login the current work acts for: this thread's, else the request's.
pub fn acting() -> Option<String> {
    THREAD
        .with(|c| c.borrow().clone())
        .or_else(|| REQUEST.try_with(|c| c.borrow().clone()).ok().flatten())
}

/// May the current work write into session `id` (running `program`)?
pub fn may_write(id: &SessionId, program: Option<&str>) -> bool {
    match acting() {
        None => true,
        Some(user) => CHECK.get().is_some_and(|check| check(&user, id, program)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_own(user: &str, id: &SessionId, _program: Option<&str>) -> bool {
        user == "mo" && id.to_string().starts_with('0')
    }

    #[test]
    fn a_named_login_writes_only_where_the_check_allows() {
        set_check(only_own);
        let own = SessionId::parse("00000000-0000-4000-8000-000000000001").expect("id");
        let other = SessionId::parse("10000000-0000-4000-8000-000000000001").expect("id");
        assert!(may_write(&other, None), "no login named");
        with_acting(Some("mo".into()), || {
            assert!(may_write(&own, None));
            assert!(!may_write(&other, None), "another's session");
        });
        assert!(may_write(&other, None), "cleared after");
    }

    #[tokio::test]
    async fn the_request_cell_holds_for_the_request_only() {
        set_check(only_own);
        let other = SessionId::parse("10000000-0000-4000-8000-000000000002").expect("id");
        scope(async {
            set_request(Some("mo".into()));
            assert!(!may_write(&other, None));
        })
        .await;
        assert!(may_write(&other, None), "outside the request");
        set_request(Some("mo".into()));
        assert!(may_write(&other, None), "no scope: nothing is named");
    }
}

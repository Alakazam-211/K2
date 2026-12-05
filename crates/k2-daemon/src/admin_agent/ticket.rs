//! The one-shot admission a writer checks before it runs for a K5 Admin
//! Agent (prd-k5-admin-agent-v3 C-4.2: "each writer the table allows
//! checks it explicitly, per toggle").
//!
//! `act` decides with the policy ([`k2_core::admin_agent::may`]) and, only
//! for `Apply`, holds a [`Ticket`] for exactly one change (this admin
//! agent, this toggle, this workspace, this value) while it calls the
//! writer on the same thread. The writer admits `Caller::AdminAgent` /
//! `Answerer::AdminAgent` only when the ticket matches; with no ticket, or
//! another change, it refuses as before. A fence off is refused here
//! whatever the ticket says (never in any policy).

use std::cell::RefCell;

use super::AdminAgentCaller;

/// One change the policy allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub admin: String,
    /// The `/cli/agent-access/set` toggle (or route toggle) name.
    pub toggle: String,
    pub workspace_id: String,
    pub value: bool,
    /// The App core an `app_core` change names (bound too).
    pub core: Option<String>,
}

thread_local! {
    static HELD: RefCell<Option<Ticket>> = const { RefCell::new(None) };
}

/// Run `f` holding `t`; the ticket is gone when `f` returns (or panics).
pub(crate) fn with_ticket<R>(t: Ticket, f: impl FnOnce() -> R) -> R {
    struct Drop0;
    impl Drop for Drop0 {
        fn drop(&mut self) {
            HELD.with(|h| *h.borrow_mut() = None);
        }
    }
    HELD.with(|h| *h.borrow_mut() = Some(t));
    let _clear = Drop0;
    f()
}

/// Does the held ticket admit `a` writing `toggle` = `value` on
/// `workspace` (an id, as `act` sends it), for App core `core`?
pub fn admits(a: &AdminAgentCaller, toggle: &str, workspace: &str, value: bool, core: Option<&str>) -> bool {
    if toggle == "fence" && !value {
        return false;
    }
    HELD.with(|h| {
        h.borrow().as_ref().is_some_and(|t| {
            t.admin == a.workspace_id() && t.toggle == toggle && t.workspace_id == workspace.trim() && t.value == value && t.core.as_deref() == core
        })
    })
}

/// The route a route toggle's writer floors on.
fn route_of(toggle: &str) -> Option<&'static str> {
    Some(match toggle {
        "dns_manage" => "/cli/dns-manage",
        "create_connections" => "/cli/agents-create-connections",
        "mail_manage" => "/cli/mail-manage",
        "db_agent_create" => "/cli/workspace/set",
        "remote_instruct" => "/cli/remote-instruct",
        _ => return None,
    })
}

/// Does the held ticket admit `a` at `path`'s floor (a route toggle's
/// writer, `switches::route_floor`)? The writer's own body names the
/// workspace and value `act` built.
pub fn admits_route(a: &AdminAgentCaller, path: &str) -> bool {
    HELD.with(|h| {
        h.borrow().as_ref().is_some_and(|t| {
            t.admin == a.workspace_id()
                && match route_of(&t.toggle) {
                    Some(route) => route == path,
                    // An `/cli/agent-access/set` toggle: that door, where
                    // `handle_access` checks the ticket again (toggle,
                    // workspace and value).
                    None => path == crate::agent_access::SET,
                }
        })
    })
}

/// Is any ticket held on this thread (tests)?
#[cfg(test)]
pub(crate) fn held() -> bool {
    HELD.with(|h| h.borrow().is_some())
}

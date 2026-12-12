//! What a session read last (the Steward's condition a, 12-04): a K5 Admin
//! Agent loosens another agent's access only on its own person's words or
//! its accepted policy, never on content it reads (mail, tickets, App
//! guests, web pages, files, other agents' messages, other servers).
//!
//! The daemon types every line into a session at one chokepoint
//! (`workspace_msg`'s framed inject), so it knows the last thing each
//! session was given. A line counts as its person's only when the Thread's
//! compose arm marks it so ([`as_person`]; S2): the person's own post from
//! the compose bar (unbound, no widget origin) by the agent's own person
//! ([`is_agents_person`]). Card answers, Members' `/cli/thread` posts,
//! widgets, guests and K2's own lines never are, whatever any env switch
//! says. Every other line, and every untrusted one, is reader content.
//!
//! [`person_line`] gives that post's Thread message id for the record.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

/// What a session read last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Its person's own words on its Thread (that post's id).
    Person { msg: String },
    /// Anything else.
    Reader,
}

#[derive(Debug, Clone)]
struct Last {
    input: Input,
    at: i64,
}

thread_local! {
    static PERSON: RefCell<Option<String>> = const { RefCell::new(None) };
}

static LAST: Mutex<Option<HashMap<String, Last>>> = Mutex::new(None);

/// Is `author` workspace `ws`'s own person, at the right role? Its
/// principal login when one is set; else the owner (the owner token or an
/// Owner login). Never a guest, an Admin or Member who isn't its person,
/// or an agent.
pub(crate) fn is_agents_person(ws: &str, author: Option<&k2_core::overlay::doc::PostAuthor>) -> bool {
    let Some(a) = author else { return false };
    // K2's own lines (`kind: system`, login `k2`: a delivery notice, the
    // bypass stop notice, a reminder) are never a person's words, whatever
    // login an agent's principal names (the Steward, 12-05).
    if a.kind == k2_core::overlay::doc::AUTHOR_SYSTEM {
        return false;
    }
    let principal: Option<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT principal_login FROM projects WHERE id = ?1", [ws], |r| r.get::<_, Option<String>>(0)).ok().flatten()
    };
    let principal = principal.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    match a.kind.as_str() {
        k2_core::overlay::doc::AUTHOR_OWNER => principal.is_none(),
        k2_core::overlay::doc::AUTHOR_USER => match principal {
            Some(p) => p == a.login,
            None => k2_core::connect_users::role_for_user(&a.login) == Some(k2_core::connect_users::Role::Owner),
        },
        _ => false,
    }
}

/// Run `f` (the compose arm's delivery of the person's own post `msg`)
/// with the lines it types in marked as the person's.
pub(crate) fn as_person<R>(msg: &str, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let before = self.0.take();
            PERSON.with(|p| *p.borrow_mut() = before);
        }
    }
    let _reset = Reset(PERSON.with(|p| p.borrow_mut().replace(msg.to_string())));
    f()
}

/// The post the current work types in for its person ([`as_person`]): a
/// held line keeps it, and is typed in under it later.
pub(crate) fn current_person() -> Option<String> {
    PERSON.with(|p| p.borrow().clone())
}

/// The chokepoint typed a line into `session`.
pub(crate) fn note(session: &str, untrusted: bool) {
    let input = match PERSON.with(|p| p.borrow().clone()) {
        Some(msg) if !untrusted => Input::Person { msg },
        _ => Input::Reader,
    };
    let mut g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(session.to_string(), Last { input, at: now() });
}

/// What `session` read last, and when; `None` when nothing was typed in.
pub fn last(session: &str) -> Option<(Input, i64)> {
    let g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(session)).map(|l| (l.input.clone(), l.at))
}

/// The post id when the last thing `session` read is its person's own
/// words from the compose bar; else `None`.
pub fn person_line(session: &str) -> Option<String> {
    let g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    match &g.as_ref()?.get(session)?.input {
        Input::Person { msg } => Some(msg.clone()),
        Input::Reader => None,
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Tests: set what `session` read last.
#[cfg(test)]
pub(crate) fn set_for_tests(session: &str, input: Input) {
    let mut g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(session.to_string(), Last { input, at: now() });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a line typed in inside `as_person` (the compose arm's mark)
    /// is the person's; an untrusted line never is.
    #[test]
    fn a_line_is_the_persons_only_inside_as_person_and_never_untrusted() {
        let s = uuid::Uuid::new_v4().to_string();
        assert_eq!(person_line(&s), None, "nothing read");
        as_person("m1", || note(&s, false));
        assert_eq!(person_line(&s).as_deref(), Some("m1"));
        note(&s, false);
        assert_eq!(person_line(&s), None, "a line outside as_person is reader content");
        as_person("m2", || note(&s, true));
        assert_eq!(person_line(&s), None, "an untrusted line is never a person's");
        assert!(PERSON.with(|p| p.borrow().is_none()), "the mark ends with as_person");
    }
}

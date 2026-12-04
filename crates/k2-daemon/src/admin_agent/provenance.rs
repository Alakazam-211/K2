//! What a session read last (the Steward's condition a, 12-04): a K5 Admin
//! Agent loosens another agent's access only on its own person's words or
//! its accepted policy, never on content it reads (mail, tickets, App
//! guests, web pages, files, other agents' messages, other servers).
//!
//! The daemon types every line into a session at one chokepoint
//! (`workspace_msg`'s framed inject), so it knows the last thing each
//! session was given. A line counts as a person's only when the Thread's
//! delivery marks it so ([`as_person`]: a person's post or card answer on
//! the agent's own Thread, never a guest's); every other line, and every
//! untrusted one, is reader content. Unknown (nothing typed in since the
//! daemon started) is reader content too.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;

/// What a session read last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// Its person's own words on its Thread.
    Person,
    /// Anything else.
    Reader,
}

thread_local! {
    static PERSON: Cell<bool> = const { Cell::new(false) };
}

static LAST: Mutex<Option<HashMap<String, (Input, i64)>>> = Mutex::new(None);

/// Run `f` (a Thread delivery of a person's own words) with the lines it
/// types in marked as the person's.
pub(crate) fn as_person<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            PERSON.with(|p| p.set(self.0));
        }
    }
    let _reset = Reset(PERSON.with(|p| p.replace(true)));
    f()
}

/// The chokepoint typed a line into `session`.
pub(crate) fn note(session: &str, untrusted: bool) {
    let input = if !untrusted && PERSON.with(Cell::get) { Input::Person } else { Input::Reader };
    let mut g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(session.to_string(), (input, now()));
}

/// What `session` read last, and when; `None` when nothing was typed in.
pub fn last(session: &str) -> Option<(Input, i64)> {
    let g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(session).copied())
}

/// Is the last thing `session` read its person's own words?
pub fn person_spoke_last(session: &str) -> bool {
    matches!(last(session), Some((Input::Person, _)))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Tests: set what `session` read last.
#[cfg(test)]
pub(crate) fn set_for_tests(session: &str, input: Input) {
    let mut g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(session.to_string(), (input, now()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_a_persons_only_inside_as_person_and_never_untrusted() {
        let s = uuid::Uuid::new_v4().to_string();
        assert_eq!(last(&s), None);
        assert!(!person_spoke_last(&s), "nothing read: not a person's words");
        as_person(|| note(&s, false));
        assert!(person_spoke_last(&s));
        note(&s, false);
        assert!(!person_spoke_last(&s), "a line outside as_person is reader content");
        as_person(|| note(&s, true));
        assert!(!person_spoke_last(&s), "an untrusted line is never a person's");
        assert!(!PERSON.with(Cell::get), "the mark ends with as_person");
    }
}

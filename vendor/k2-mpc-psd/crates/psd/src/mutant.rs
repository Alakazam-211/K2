//! Planted bugs, for the rows that prove the verb path's checks can fail (`tests/verbs_session.rs`,
//! `tests/verbs_corpus.rs`). Without the test-only `mutants` feature, [`active`] is a constant
//! `false` and nothing else here exists. The plants:
//!
//! - `neighbour-touched`: `layer hide` and `layer unhide` also flip the next layer's hidden flag;
//! - `in-place`: [`crate::command::run`] puts `layer opacity`'s output straight into the file on
//!   disk instead of making a version through the kit;
//! - `claim-ignored`: [`crate::command::run`] ignores every claim;
//! - `parallel-runs`: each verb edits the first version it saw on this thread, as two runs from
//!   one base would (the second run's output drops the first's change);
//! - `verb-log-skipped`: [`crate::command::run`] never hands a version's verb log to the kit;
//! - `verb-log-on-refusal`: [`crate::command::run`] logs a refused call as if it made the version
//!   it ran on, and hands that log to the kit;
//! - `digest-skipped`: [`crate::command::logged_argv`] keeps every argument as given, bulk
//!   payloads too.

#[cfg(feature = "mutants")]
mod on {
    use std::cell::{Cell, RefCell};

    thread_local! {
        static ACTIVE: Cell<Option<&'static str>> = const { Cell::new(None) };
        static SEEN: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    }

    /// Puts back the mutant planted before, when dropped: also when `f` panics.
    struct Restore(Option<&'static str>);

    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.with(|a| a.set(self.0));
            SEEN.with(|s| s.borrow_mut().take());
        }
    }

    /// Runs `f` with the mutant `name` planted on this thread; the one planted before comes back
    /// after, also when `f` panics.
    pub fn with<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
        SEEN.with(|s| s.borrow_mut().take());
        let _restore = Restore(ACTIVE.with(|a| a.replace(Some(name))));
        f()
    }

    /// Whether the mutant `name` is planted on this thread.
    pub fn active(name: &str) -> bool {
        ACTIVE.with(|a| a.get() == Some(name))
    }

    /// The first bytes `remember` was given on this thread since the plant began.
    pub fn remember(bytes: &[u8]) -> Vec<u8> {
        SEEN.with(|s| s.borrow_mut().get_or_insert_with(|| bytes.to_vec()).clone())
    }
}

#[cfg(feature = "mutants")]
pub use on::{active, remember, with};

/// Whether the mutant `name` is planted: never, without the `mutants` feature.
#[cfg(not(feature = "mutants"))]
#[inline]
pub fn active(_name: &str) -> bool {
    false
}

/// `bytes` itself: without the `mutants` feature nothing is remembered.
#[cfg(not(feature = "mutants"))]
#[inline]
pub fn remember(bytes: &[u8]) -> Vec<u8> {
    bytes.to_vec()
}

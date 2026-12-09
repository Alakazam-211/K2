//! Planted bugs, for the rows that prove the checks can fail (`tests/mutants.rs`). Test-only:
//! without the `dwg_format_mutants` cfg (which only the plant runner sets, through `RUSTFLAGS`),
//! [`active`] is a constant `false` and nothing else here exists.
//! It is no feature: no user of the crate can turn it on.

#[cfg(dwg_format_mutants)]
mod on {
    use std::cell::Cell;

    thread_local! {
        static ACTIVE: Cell<Option<&'static str>> = const { Cell::new(None) };
    }

    /// Puts back the mutant planted before, when dropped: also when `f` panics.
    struct Restore(Option<&'static str>);

    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.with(|a| a.set(self.0));
        }
    }

    /// Runs `f` with the mutant `name` planted on this thread; the one planted before comes back
    /// after, also when `f` panics.
    pub fn with<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
        let _restore = Restore(ACTIVE.with(|a| a.replace(Some(name))));
        f()
    }

    /// Whether the mutant `name` is planted on this thread.
    pub fn active(name: &str) -> bool {
        ACTIVE.with(|a| a.get() == Some(name))
    }
}

#[cfg(dwg_format_mutants)]
pub use on::{active, with};

/// Whether the mutant `name` is planted: never, without the `dwg_format_mutants` cfg.
#[cfg(not(dwg_format_mutants))]
#[inline]
pub fn active(_name: &str) -> bool {
    false
}

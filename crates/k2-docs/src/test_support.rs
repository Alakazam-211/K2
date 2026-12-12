//! Test-only temp home and scratch helpers for `k2-docs` unit tests.
//!
//! Uses `k2_core::test_env::TempHome` so all `$HOME` mutations serialize on
//! the same shared env lock as `k2-core` and `k2-daemon`.

#![cfg(test)]

/// RAII temp `$HOME` holding `k2_core::test_env::lock`.
pub(crate) type TempHome = k2_core::test_env::TempHome;

/// Synchronous closure form of [`TempHome`].
pub(crate) fn with_temp_home<F: FnOnce()>(f: F) {
    let _home = TempHome::new();
    f();
}

/// Scratch folder under the OS temp dir, removed on drop.
pub(crate) struct Scratch(std::path::PathBuf);

impl Scratch {
    pub(crate) fn new() -> Self {
        let p = std::env::temp_dir().join(format!("k2-scratch-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).expect("scratch dir");
        Scratch(p)
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

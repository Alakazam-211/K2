//! Multiplayer live docs and board files subsystem for `k2-daemon`.
//!
//! Isolates the vendored multiplayer kit (`k2-mpc-*`), the export/preview
//! worker host crates (`k2-export`, `k2-deckrender`, `k2-scenerender`), and
//! preview cache AEAD (`chacha20poly1305`) into their own workspace crate so
//! they compile in parallel with `k2-daemon` and cache across daemon edits.

pub mod board_file;
pub mod docs;
pub mod events;
pub mod host_bridge;
pub mod path_jail;
#[cfg(test)]
pub(crate) mod test_support;

/// Re-export of the kit's temp-file predicate so `k2-daemon::fs_live` does not
/// need a direct dependency on `k2-mpc-base`.
pub fn is_write_temp(file_name: &str) -> bool {
    k2_mpc_base::session::is_write_temp(file_name)
}

/// Re-exports used by `k2-daemon` integration tests without pulling these
/// crates directly into `k2-daemon/Cargo.toml`.
pub use k2_mpc_base as mpc_base;
pub use k2_mpc_text as mpc_text;

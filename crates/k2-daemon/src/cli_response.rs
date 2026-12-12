//! Shared response shape used by every `/cli/*` route handler.
//!
//! Defined in [`k2_daemon_ctx::cli_response`] and re-exported here so
//! daemon modules and integration tests keep their existing import path
//! while extracted subsystem crates depend only on `k2-daemon-ctx`.

pub use k2_daemon_ctx::cli_response::CliResponse;

//! Shared leaf context and response types for the daemon and extracted
//! subsystem crates.
//!
//! Deliberately tiny with zero dependencies on `k2-core` or `k2-daemon`:
//! extracted subsystem crates (`k2-sql`, `k2-docs`, `k2-compute-ctl`, etc.)
//! depend on this crate for [`CliResponse`], pure `/cli/*` parameter and
//! response helpers ([`cli`]), structured route [`Refusal`] responses
//! ([`refusal`]), and pure HTTP token/header parsing ([`http`]).

pub mod cli;
pub mod cli_response;
pub mod http;
pub mod refusal;

pub use cli_response::CliResponse;
pub use refusal::{no, refusal_response, status_line, Refusal, R};

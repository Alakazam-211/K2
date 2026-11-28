//! Wake-when heartbeats (prd-heartbeat-when-v1, 0.46.19): a heartbeat that
//! fires only when a check finds something. The check is a plain `k2 job`
//! named `<heartbeat>.when` (same sandbox, passport, secrets and logs); the
//! pairing, the contract and the pure rules are
//! `k2_core::heartbeats::checks` (migration 0343).
//!
//! - [`routes`]: the `/cli/heartbeat/*` side (add and edit with a check,
//!   `check`, the `when` object on list and show, a purge's cleanup) and
//!   the job-passport rule (a job run may only fire and read heartbeats).
//! - [`run`]: the jobs runner's hooks (env, stdout tee, result, streak,
//!   release of what was found).
//! - [`pair`]: the pair's writes and Thread lines. [`view`]: what clients
//!   read.

pub mod pair;
pub mod routes;
pub mod run;
pub mod view;

#[cfg(test)]
mod tests;

use crate::cli_response::CliResponse;

/// A refusal with its status, code and hint (the CLIs print the hint; code
/// `usage` exits 2, `forbidden` 3, the rest 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub code: String,
    pub hint: String,
}

impl Refusal {
    pub fn new(status: u16, code: &str, hint: impl Into<String>) -> Refusal {
        Refusal { status, code: code.to_string(), hint: hint.into() }
    }

    pub fn response(&self) -> CliResponse {
        let status = match self.status {
            400 => "400 Bad Request",
            403 => "403 Forbidden",
            404 => "404 Not Found",
            409 => "409 Conflict",
            _ => "500 Internal Server Error",
        };
        CliResponse {
            status,
            content_type: "application/json",
            body: serde_json::json!({ "ok": false, "error": { "code": self.code, "hint": self.hint } }).to_string(),
        }
    }
}

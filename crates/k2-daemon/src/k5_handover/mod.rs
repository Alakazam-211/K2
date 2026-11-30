//! The K2 side of the handover to K5, in K2's daemon (PRD v2.1; the rules
//! are in `k2_core::k5_bridge`, shared with the app).
//!
//! - [`boot::first`]: the first thing `main` does: a pending switch stops
//!   the daemon (exit 77) before anything reads the environment, receives
//!   a hand-off or takes the lock; then the vault retire mode; then K5's
//!   marker.
//! - [`arm`]: `POST /cli/k5-handover/arm`, the person's step (Touch ID or
//!   the login password on a Mac, Windows Hello on Windows) before anything
//!   is read; on a Mac it then opens the handover socket for 15 minutes.
//! - [`retire_mode`]: `k2-daemon --retire-k2-vault-keys`.
//! - [`floor`]: the lowest K5 K2 serves, stored so it only rises.
//!
//! The K2 Connect renewal freeze for a served session is in
//! `k2_core::tunnel::lease` (it reads the serve record).

pub mod arm;
pub mod boot;
pub mod floor;
pub mod move_back_mode;
pub mod retire_mode;

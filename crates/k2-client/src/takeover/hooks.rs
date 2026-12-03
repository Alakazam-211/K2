//! The steps the takeover runs but other rows own, as one narrow trait.
//!
//! - `receive-handover` (PRD 6.9 step 2, the receiver helper, C6): before
//!   K2's app quits, while K2's daemon still serves.
//! - `write-vault-key` (step 6, C6): after K2's daemon is stopped and its
//!   jobs retired, while the engine holds `daemon.lock`.
//! - `keychain-check` (step 8): after the engine let go of the home,
//!   before K5's daemon starts.
//!
//! The engine calls each hook in its slot ([`Place`]), journals it like its
//! own steps, and undoes it in reverse on any later failure. A hook never
//! touches the journal itself; what its undo needs goes back as `data`.
//! The home move is not a hook: K5's daemon runs it at boot (the 12-02
//! ruling, PRD 11.3).

use serde_json::Value;

use super::plan::Plan;

/// Where in the order a hook runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// After the pending flag, before K2's app quits (step 2).
    BeforeQuit,
    /// After K2's jobs are retired, while the engine holds `daemon.lock`
    /// (step 6).
    WhileLocked,
    /// After the engine let go of the home, before K5's daemon starts
    /// (step 8).
    BeforeStart,
}

pub trait HandStep {
    /// The journal name (`receive-handover`).
    fn id(&self) -> &'static str;
    /// Where it runs.
    fn place(&self) -> Place;
    /// Checked before the takeover touches anything. `Err` refuses the
    /// whole takeover with nothing changed.
    fn preflight(&self, plan: &Plan) -> Result<(), String>;
    /// Do it. `Ok((detail, data))`: `data` is handed back to [`undo`].
    /// On `Err` the hook must leave things as they were, or as its undo
    /// (called next, with `Value::Null`) can put them back. A
    /// `session_sha` string in `data` (the receiver's) goes into the
    /// handoff file.
    ///
    /// [`undo`]: HandStep::undo
    fn apply(&self, plan: &Plan) -> Result<(String, Value), String>;
    /// Put things back. Must be safe to call after a half-done or failed
    /// apply, and twice. The vault hook's undo deletes every K5 vault
    /// item (MUST 3: before the handoff file says `aborted`).
    fn undo(&self, plan: &Plan, data: &Value) -> Result<(), String>;
    /// After every step of an undo, whether or not this hook's step began
    /// (a crash may have left its items with no journal entry): the
    /// receiver's `delete_k5_handover_items()` (PRD 12.2). `committed` is
    /// the engine's decision, taken once under its veto before any undo
    /// step (M1; an undo never reaches here after a commit); the receiver's
    /// sweep reads `committed_in` again at its delete. Runs before the
    /// handoff file says `aborted` (MUST 3); an error keeps the journal and
    /// the undo is tried again at the next launch.
    fn after_undo(&self, _plan: &Plan, _committed: bool) -> Result<(), String> {
        Ok(())
    }
}

/// The receiver's session digest in a hook's `data` (the receiver lane's
/// `Received.sessionSha256`; `session_sha` accepted too).
pub fn session_sha_of(data: &Value) -> Option<&str> {
    data.get("sessionSha256").or_else(|| data.get("session_sha")).and_then(Value::as_str)
}

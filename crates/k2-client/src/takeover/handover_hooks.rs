//! The receiver's two steps in the takeover (PRD 6.9 steps 2 and 6), on
//! the receiver lane's helper (`k5_bridge::receive::control::HelperClient`,
//! `K5 Handover.app`): one helper process from `receive-handover` to
//! `write-vault-key`, holding the vault key in memory between them.
//!
//! - `receive-handover` (before K2's app quits): `start`. The helper checks
//!   K2's daemon, receives the bundle and writes K5's non-vault items. Its
//!   answer (names and counts, never a secret) becomes the import record
//!   `received` the engine writes in K2's home (it moves with the home) and
//!   the handoff file's session digest. Undo: `abort` (the helper deletes
//!   what it wrote and K2 hears `rolled-back`), then the pipe closes.
//! - `write-vault-key` (after `stop-old`, under the engine's `daemon.lock`):
//!   `write-vault`, retried while the helper answers `k2-still-running`
//!   (it writes only once K2's daemon has exited); then the helper ends.
//! - After any undo, whether or not either step's journal entry is there
//!   (a crash): every `dev.k5.vault` item is deleted (PRD 12.2), before the
//!   pending flag goes and before the handoff file says `aborted` (MUST 3).
//!
//! The pipe is a trait so the rules run in tests with a fake helper.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::hooks::{HandStep, Place};
use super::plan::Plan;
use crate::k5_bridge::receive::control::Answer;
use crate::k5_bridge::receive::{Received, VaultWritten};

/// The answer that means "ask again once K2's daemon has exited".
pub const K2_STILL_RUNNING: &str = "k2-still-running";
/// How long `write-vault-key` keeps asking while K2's daemon exits.
pub const WRITE_VAULT_WAIT: Duration = Duration::from_secs(30);

/// The helper's control pipe, as the engine uses it.
pub trait HelperPipe {
    fn start(&mut self) -> Result<Answer<Received>, String>;
    fn write_vault(&mut self) -> Result<Answer<VaultWritten>, String>;
    /// `abort`, then close the pipe and wait for the helper.
    fn abort_and_close(self: Box<Self>) -> Result<(), String>;
    /// Close the pipe and wait for the helper (after `write-vault`).
    fn close(self: Box<Self>) -> Result<(), String>;
}

impl HelperPipe for crate::k5_bridge::receive::control::HelperClient {
    fn start(&mut self) -> Result<Answer<Received>, String> {
        crate::k5_bridge::receive::control::HelperClient::start(self).map_err(|e| e.to_string())
    }
    fn write_vault(&mut self) -> Result<Answer<VaultWritten>, String> {
        crate::k5_bridge::receive::control::HelperClient::write_vault(self).map_err(|e| e.to_string())
    }
    fn abort_and_close(mut self: Box<Self>) -> Result<(), String> {
        let asked = crate::k5_bridge::receive::control::HelperClient::abort(&mut self).map_err(|e| e.to_string());
        let closed = (*self).finish().map_err(|e| e.to_string());
        asked.map(|_| ())?;
        closed.map(|_| ())
    }
    fn close(self: Box<Self>) -> Result<(), String> {
        (*self).finish().map(|_| ()).map_err(|e| e.to_string())
    }
}

/// What the two steps share: how to start the helper, the running one,
/// and how to delete K5's vault items.
pub struct Handover<'a> {
    spawn: &'a dyn Fn() -> Result<Box<dyn HelperPipe>, String>,
    delete_vault_items: &'a dyn Fn() -> Result<Vec<String>, String>,
    now: &'a dyn Fn() -> u64,
    helper: RefCell<Option<Box<dyn HelperPipe>>>,
    /// How long to keep asking `write-vault` (tests shorten it).
    pub write_wait: Duration,
}

impl<'a> Handover<'a> {
    pub fn new(
        spawn: &'a dyn Fn() -> Result<Box<dyn HelperPipe>, String>,
        delete_vault_items: &'a dyn Fn() -> Result<Vec<String>, String>,
        now: &'a dyn Fn() -> u64,
    ) -> Handover<'a> {
        Handover { spawn, delete_vault_items, now, helper: RefCell::new(None), write_wait: WRITE_VAULT_WAIT }
    }

    /// The two steps, for the engine's hook list.
    pub fn steps(&'a self) -> (ReceiveHandover<'a>, WriteVaultKey<'a>) {
        (ReceiveHandover(self), WriteVaultKey(self))
    }
}

fn refusal(r: &crate::k5_bridge::receive::Refused) -> String {
    if r.detail.is_empty() { r.reason.clone() } else { format!("{}: {}", r.reason, r.detail) }
}

pub struct ReceiveHandover<'a>(&'a Handover<'a>);
pub struct WriteVaultKey<'a>(&'a Handover<'a>);

impl HandStep for ReceiveHandover<'_> {
    fn id(&self) -> &'static str {
        "receive-handover"
    }
    fn place(&self) -> Place {
        Place::BeforeQuit
    }
    fn preflight(&self, _plan: &Plan) -> Result<(), String> {
        Ok(())
    }
    fn apply(&self, _plan: &Plan) -> Result<(String, Value), String> {
        let h = self.0;
        let mut helper = (h.spawn)()?;
        match helper.start() {
            Ok(Answer::Ok(got)) => {
                let rec = crate::k5_bridge::import_record::ImportRecord::received(&got, (h.now)());
                let data = json!({
                    "sessionSha256": got.session_sha256.clone().unwrap_or_default(),
                    "importRecord": serde_json::to_value(&rec).map_err(|e| e.to_string())?,
                    "vault": got.vault,
                    "written": got.written.len(),
                });
                *h.helper.borrow_mut() = Some(helper);
                Ok((format!("received from K2 {}: {} item(s), vault key {}", got.k2_version, got.written.len(), got.vault), data))
            }
            Ok(Answer::Refused(r)) => {
                let _ = helper.abort_and_close();
                Err(refusal(&r))
            }
            Err(e) => {
                let _ = helper.abort_and_close();
                Err(format!("the handover helper: {e}"))
            }
        }
    }
    fn undo(&self, _plan: &Plan, _data: &Value) -> Result<(), String> {
        // A running helper takes back what it wrote; one that is gone (a
        // crash) undid itself when its pipe closed, and after_undo deletes
        // any K5 vault item left.
        match self.0.helper.borrow_mut().take() {
            Some(helper) => helper.abort_and_close(),
            None => Ok(()),
        }
    }
}

impl HandStep for WriteVaultKey<'_> {
    fn id(&self) -> &'static str {
        "write-vault-key"
    }
    fn place(&self) -> Place {
        Place::WhileLocked
    }
    fn preflight(&self, _plan: &Plan) -> Result<(), String> {
        Ok(())
    }
    fn apply(&self, _plan: &Plan) -> Result<(String, Value), String> {
        let h = self.0;
        let mut slot = h.helper.borrow_mut();
        let helper = slot.as_mut().ok_or("the handover helper isn't running (this run didn't receive the handover)")?;
        let deadline = Instant::now() + h.write_wait;
        loop {
            match helper.write_vault() {
                Ok(Answer::Ok(w)) => {
                    let helper = slot.take().expect("the helper");
                    helper.close()?;
                    return Ok((format!("wrote {} vault item(s)", w.written.len()), json!({"written": w.written.len()})));
                }
                Ok(Answer::Refused(r)) if r.reason == K2_STILL_RUNNING && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Ok(Answer::Refused(r)) => return Err(refusal(&r)),
                Err(e) => return Err(format!("the handover helper: {e}")),
            }
        }
    }
    fn undo(&self, _plan: &Plan, _data: &Value) -> Result<(), String> {
        // The vault items go in after_undo (every K5 vault item, any account).
        Ok(())
    }
    fn after_undo(&self, _plan: &Plan) -> Result<(), String> {
        (self.0.delete_vault_items)().map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k5_bridge::receive::Refused;
    use std::rc::Rc;

    #[derive(Default)]
    struct Script {
        start: Option<Answer<Received>>,
        /// `write-vault` answers, in order.
        writes: Vec<Answer<VaultWritten>>,
        log: Vec<String>,
    }

    struct Fake(Rc<RefCell<Script>>);
    impl HelperPipe for Fake {
        fn start(&mut self) -> Result<Answer<Received>, String> {
            let mut s = self.0.borrow_mut();
            s.log.push("start".into());
            s.start.take().ok_or("no answer".into())
        }
        fn write_vault(&mut self) -> Result<Answer<VaultWritten>, String> {
            let mut s = self.0.borrow_mut();
            s.log.push("write-vault".into());
            if s.writes.is_empty() {
                return Err("no answer".into());
            }
            Ok(s.writes.remove(0))
        }
        fn abort_and_close(self: Box<Self>) -> Result<(), String> {
            self.0.borrow_mut().log.push("abort".into());
            Ok(())
        }
        fn close(self: Box<Self>) -> Result<(), String> {
            self.0.borrow_mut().log.push("close".into());
            Ok(())
        }
    }

    fn received() -> Received {
        Received {
            from_version: "0.46.20".into(),
            hosts: Vec::new(),
            written: vec!["dev.k5.connect.account/session".into()],
            vault: true,
            session_sha256: Some("d".repeat(64)),
            k2_version: "0.46.20".into(),
            k2_cdhash: "ab".into(),
        }
    }

    fn still() -> Answer<VaultWritten> {
        Answer::Refused(Refused { reason: K2_STILL_RUNNING.into(), detail: String::new() })
    }

    fn plan() -> Plan {
        let own = super::super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5"], version: "0.47.0" };
        Plan::for_this_mac(std::path::Path::new("/Users/p"), std::path::Path::new("/Applications/K5.app"), std::path::Path::new("/d"), std::path::Path::new("/c"), &own).unwrap()
    }

    #[test]
    fn receive_then_write_the_vault_after_k2_stopped() {
        let s = Rc::new(RefCell::new(Script {
            start: Some(Answer::Ok(received())),
            writes: vec![still(), still(), Answer::Ok(VaultWritten { written: vec!["dev.k5.vault/kek".into()] })],
            ..Default::default()
        }));
        let s2 = s.clone();
        let spawn = move || -> Result<Box<dyn HelperPipe>, String> { Ok(Box::new(Fake(s2.clone()))) };
        let deleted = RefCell::new(0);
        let del = || -> Result<Vec<String>, String> {
            *deleted.borrow_mut() += 1;
            Ok(Vec::new())
        };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &now);
        let (r, w) = h.steps();
        let (_, data) = r.apply(&plan()).unwrap();
        assert_eq!(super::super::hooks::session_sha_of(&data), Some("d".repeat(64).as_str()));
        assert_eq!(data["importRecord"]["result"], "received", "the receiver lane's ImportRecord::received()");
        assert!(!data.to_string().contains("kek\""), "names and counts only");
        let (detail, _) = w.apply(&plan()).unwrap();
        assert!(detail.contains("1 vault item"));
        // k2-still-running twice, retried, then written; the helper closed.
        assert_eq!(s.borrow().log, vec!["start", "write-vault", "write-vault", "write-vault", "close"]);
        assert_eq!(*deleted.borrow(), 0);
    }

    /// A refused start (K2 not genuine, a squatted item…) takes back what
    /// the helper wrote and fails the step; a later undo deletes every K5
    /// vault item.
    #[test]
    fn a_refused_start_aborts_and_the_undo_deletes_vault_items() {
        let s = Rc::new(RefCell::new(Script {
            start: Some(Answer::Refused(Refused { reason: "k2-not-genuine".into(), detail: "listener".into() })),
            ..Default::default()
        }));
        let s2 = s.clone();
        let spawn = move || -> Result<Box<dyn HelperPipe>, String> { Ok(Box::new(Fake(s2.clone()))) };
        let deleted = RefCell::new(0);
        let del = || -> Result<Vec<String>, String> {
            *deleted.borrow_mut() += 1;
            Ok(vec!["kek".into()])
        };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &now);
        let (r, w) = h.steps();
        assert!(r.apply(&plan()).unwrap_err().starts_with("k2-not-genuine"));
        assert_eq!(s.borrow().log, vec!["start", "abort"]);
        w.after_undo(&plan()).unwrap();
        assert_eq!(*deleted.borrow(), 1);
    }

    /// K2's daemon that never exits: write-vault gives up after its wait
    /// and fails the step (the engine undoes).
    #[test]
    fn write_vault_gives_up_while_k2_still_runs() {
        let s = Rc::new(RefCell::new(Script { start: Some(Answer::Ok(received())), writes: vec![still(); 200], ..Default::default() }));
        let s2 = s.clone();
        let spawn = move || -> Result<Box<dyn HelperPipe>, String> { Ok(Box::new(Fake(s2.clone()))) };
        let del = || -> Result<Vec<String>, String> { Ok(Vec::new()) };
        let now = || 1u64;
        let mut h = Handover::new(&spawn, &del, &now);
        h.write_wait = Duration::from_millis(600);
        let (r, w) = h.steps();
        r.apply(&plan()).unwrap();
        assert!(w.apply(&plan()).unwrap_err().starts_with(K2_STILL_RUNNING));
        // The undo of receive-handover aborts the still-running helper.
        r.undo(&plan(), &Value::Null).unwrap();
        assert_eq!(s.borrow().log.last().map(String::as_str), Some("abort"));
    }

    /// After a crash the helper is gone: write-vault refuses, never writes.
    #[test]
    fn write_vault_without_this_runs_helper_refuses() {
        let spawn = || -> Result<Box<dyn HelperPipe>, String> { Err("unused".into()) };
        let del = || -> Result<Vec<String>, String> { Ok(Vec::new()) };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &now);
        let (_, w) = h.steps();
        assert!(w.apply(&plan()).unwrap_err().contains("isn't running"));
    }
}

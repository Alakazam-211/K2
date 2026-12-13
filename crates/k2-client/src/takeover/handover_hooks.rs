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
//!   K2 opens its socket at the person's confirm, before its app has
//!   gathered what it hands over (it asks each saved server for its id, up
//!   to 5 seconds each), and answers `no-app-set` until then, its arm
//!   unspent. That one answer is asked again, each time with a new helper
//!   making every check again ([`K2Wait`]); any other answer ends it.
//! - `write-vault-key` (after `stop-old`, under the engine's `daemon.lock`):
//!   `write-vault`, retried while the helper answers `k2-still-running`
//!   (it writes only once K2's daemon has exited); then the helper ends.
//! - `app-reads-handover` (after `release-home`, before K5's daemon
//!   starts): K5's app reads every item written for it, interaction off
//!   (the helper checks only access lists; the readers check themselves,
//!   [`super::reads`]). One it can't read fails the step and the takeover
//!   undoes. K5's daemon reads its own before the commit marker.
//! - After any undo, whether or not a step's journal entry is there (a
//!   crash): every item the handover can have written under K5's names is
//!   deleted (the receiver's `delete_k5_handover_items`, PRD 12.2), before
//!   the pending flag goes and before the handoff file says `aborted`
//!   (MUST 3). It is refused once K5 has committed: [`sweep_after_undo`]
//!   passes the receiver's `committed_in(real_home)`, read at that call
//!   (the marker, or K5's import record `stored`), never a value read
//!   earlier; the engine's own marker check refuses before it, too.
//!
//! The pipe is a trait so the rules run in tests with a fake helper.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::hooks::{HandStep, Place};
use super::plan::Plan;
use crate::brand::PRODUCT_NAME;
use crate::k5_bridge::receive::control::Answer;
use crate::k5_bridge::receive::{Received, VaultWritten};

/// The answer that means "ask again once K2's daemon has exited".
pub const K2_STILL_RUNNING: &str = "k2-still-running";
/// How long `write-vault-key` keeps asking while K2's daemon exits.
pub const WRITE_VAULT_WAIT: Duration = Duration::from_secs(30);

/// The helper's words for K2's `no-app-set` (`serve.rs`, the same in every
/// K2 that serves): its app hasn't handed over the app's own items yet.
pub const K2_STILL_GATHERING: &str = "k2-refused:no-app-set";
/// The step's error when K2 was still gathering at the end of the wait.
pub const NOT_HANDED_OVER: &str = "k2-not-handed-over";
/// The step's error when K2 went away while K5 waited for it.
pub const K2_CLOSED: &str = "k2-closed-handing-over";
/// How long `receive-handover` waits for K2's app: 20 saved servers that
/// don't answer take it 100 seconds.
pub const RECEIVE_WAIT: Duration = Duration::from_secs(180);

static WAITING_FOR_K2: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `receive-handover` is waiting for K2's app to hand over, for the screen.
pub fn waiting_for_k2() -> bool {
    WAITING_FOR_K2.load(std::sync::atomic::Ordering::SeqCst)
}

/// The wait for K2's app: its clock (tests have their own) and whether
/// K2's app still runs.
pub struct K2Wait<'a> {
    pub limit: Duration,
    /// Since any fixed moment; never goes back.
    pub clock: &'a dyn Fn() -> Duration,
    pub pause: &'a dyn Fn(Duration),
    pub k2_app_runs: &'a dyn Fn() -> bool,
}

/// [`K2Wait::clock`] for real.
pub fn real_clock() -> Duration {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

impl<'a> K2Wait<'a> {
    pub fn real(k2_app_runs: &'a dyn Fn() -> bool) -> K2Wait<'a> {
        K2Wait { limit: RECEIVE_WAIT, clock: &real_clock, pause: &std::thread::sleep, k2_app_runs }
    }
}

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

/// The undo's sweep (PRD 12.2, the Steward's receiver review): every item
/// under K5's names, with `committed` = `committed_in(real_home)` read
/// here, right before the delete, so a commit that landed a moment ago
/// (the marker, or the import record `stored`) is seen and nothing of
/// K5's own is swept.
///
/// 0.47.3: K5's vault items go first through `daemon_vault_sweep` (on a
/// Mac `k5-daemon --k5-vault-sweep`): the helper writes them trusting K5's
/// daemon only, owner entry included, so K5's app can't delete them
/// (errSecInvalidOwnerEdit, -25244, 12-09). Then this program's own sweep
/// of every item under K5's names, which goes on past a failure; every
/// failure of either is in the error.
pub fn sweep_after_undo(
    kc: &dyn crate::k5_bridge::keychain::Keychain,
    names: &crate::k5_bridge::receive::K5Names,
    real_home: &std::path::Path,
    daemon_vault_sweep: &dyn Fn() -> Result<(), String>,
) -> Result<Vec<String>, String> {
    if crate::k5_bridge::receive::committed_in(real_home) {
        return Err("K5 has committed: the handover's items are K5's own now".into());
    }
    let by_daemon = daemon_vault_sweep().map_err(|e| format!("K5's daemon's vault sweep: {e}"));
    let committed = crate::k5_bridge::receive::committed_in(real_home);
    match (by_daemon, crate::k5_bridge::receive::delete_k5_handover_items(kc, names, committed)) {
        (Ok(()), done) => done,
        // Nothing is left under K5's names (this program's sweep checks).
        (Err(d), Ok(gone)) => {
            crate::log_debug!("[takeover] {d}; this program's sweep left none");
            Ok(gone)
        }
        (Err(d), Err(e)) => Err(format!("{d}; {e}")),
    }
}

/// What the steps share: how to start the helper, the running one, how
/// to delete the handover's items (in a real run [`sweep_after_undo`]) and
/// how K5's app reads its own.
pub struct Handover<'a> {
    spawn: &'a dyn Fn() -> Result<Box<dyn HelperPipe>, String>,
    delete_items: &'a dyn Fn() -> Result<Vec<String>, String>,
    app_reads: &'a dyn Fn() -> Result<usize, String>,
    now: &'a dyn Fn() -> u64,
    helper: RefCell<Option<Box<dyn HelperPipe>>>,
    /// How long to keep asking `write-vault` (tests shorten it).
    pub write_wait: Duration,
    k2: K2Wait<'a>,
}

impl<'a> Handover<'a> {
    pub fn new(
        spawn: &'a dyn Fn() -> Result<Box<dyn HelperPipe>, String>,
        delete_items: &'a dyn Fn() -> Result<Vec<String>, String>,
        app_reads: &'a dyn Fn() -> Result<usize, String>,
        now: &'a dyn Fn() -> u64,
        k2: K2Wait<'a>,
    ) -> Handover<'a> {
        Handover { spawn, delete_items, app_reads, now, helper: RefCell::new(None), write_wait: WRITE_VAULT_WAIT, k2 }
    }

    /// `start`, and again while K2 answers that its app is still gathering.
    /// Every try is a new helper: it connects, checks who listens and asks,
    /// as the first did, and a refused one wrote nothing.
    fn receive(&self) -> Result<(Box<dyn HelperPipe>, Received), String> {
        struct Waiting;
        impl Drop for Waiting {
            fn drop(&mut self) {
                WAITING_FOR_K2.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _waiting = Waiting;
        let began = (self.k2.clock)();
        let mut k2_app_seen = false;
        for tries in 0u32.. {
            let mut helper = (self.spawn)()?;
            let refused = match helper.start() {
                Ok(Answer::Ok(got)) => return Ok((helper, got)),
                Ok(Answer::Refused(r)) => r,
                Err(e) => {
                    let _ = helper.abort_and_close();
                    return Err(format!("the handover helper: {e}"));
                }
            };
            let _ = helper.abort_and_close();
            if tries > 0 && refused.reason == "k2-not-armed" {
                return Err(format!("{K2_CLOSED}: K2 stopped while {PRODUCT_NAME} waited for its handover"));
            }
            if refused.reason != K2_STILL_GATHERING {
                return Err(refusal(&refused));
            }
            // K2's app is what hands over: gone, nothing will come. Only
            // once it was seen: an app somewhere else isn't found at all.
            let runs = (self.k2.k2_app_runs)();
            if k2_app_seen && !runs {
                return Err(format!("{K2_CLOSED}: K2's app closed while {PRODUCT_NAME} waited for its handover"));
            }
            k2_app_seen |= runs;
            let waited = (self.k2.clock)().saturating_sub(began);
            if waited >= self.k2.limit {
                return Err(format!("{NOT_HANDED_OVER}: K2's app hadn't handed over after {} seconds", waited.as_secs()));
            }
            WAITING_FOR_K2.store(true, std::sync::atomic::Ordering::SeqCst);
            // Each try is a line in K2's audit: every second at first.
            (self.k2.pause)(Duration::from_secs(if tries < 5 { 1 } else { 3 }));
        }
        unreachable!("the loop only returns")
    }

    /// The three steps, for the engine's hook list.
    pub fn steps(&'a self) -> (ReceiveHandover<'a>, WriteVaultKey<'a>, AppReadsHandover<'a>) {
        (ReceiveHandover(self), WriteVaultKey(self), AppReadsHandover(self))
    }
}

fn refusal(r: &crate::k5_bridge::receive::Refused) -> String {
    if r.detail.is_empty() { r.reason.clone() } else { format!("{}: {}", r.reason, r.detail) }
}

pub struct ReceiveHandover<'a>(&'a Handover<'a>);
pub struct WriteVaultKey<'a>(&'a Handover<'a>);
pub struct AppReadsHandover<'a>(&'a Handover<'a>);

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
        let (helper, got) = h.receive()?;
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
    fn undo(&self, _plan: &Plan, _data: &Value) -> Result<(), String> {
        // A running helper takes back what it wrote; one that is gone (a
        // crash) undid itself when its pipe closed, and after_undo deletes
        // any item left under K5's names.
        match self.0.helper.borrow_mut().take() {
            Some(helper) => helper.abort_and_close(),
            None => Ok(()),
        }
    }
    fn after_undo(&self, _plan: &Plan, committed: bool) -> Result<(), String> {
        // The engine saw the marker: no sweep (the undo stays unfinished).
        if committed {
            return Err("K5 has committed: the handover's items are K5's own now".into());
        }
        // The sweep reads committed_in itself, at the delete.
        (self.0.delete_items)().map(|_| ())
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
        // The items go in receive-handover's after_undo (every item under
        // K5's names, any account).
        Ok(())
    }
}

impl HandStep for AppReadsHandover<'_> {
    fn id(&self) -> &'static str {
        "app-reads-handover"
    }
    fn place(&self) -> Place {
        Place::BeforeStart
    }
    fn preflight(&self, _plan: &Plan) -> Result<(), String> {
        Ok(())
    }
    fn apply(&self, _plan: &Plan) -> Result<(String, Value), String> {
        let n = (self.0.app_reads)().map_err(|e| format!("K5's app can't read what the handover wrote for it: {e}"))?;
        Ok((format!("K5's app reads its {n} handed-over item(s)"), json!({"read": n})))
    }
    fn undo(&self, _plan: &Plan, _data: &Value) -> Result<(), String> {
        // Read only.
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[path = "k2_wait_tests.rs"]
mod k2_wait_tests;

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
            from_version: crate::takeover_marker::bridge_version().into(),
            hosts: Vec::new(),
            written: vec!["dev.k5.connect.account/session".into()],
            vault: true,
            session_sha256: Some("d".repeat(64)),
            k2_version: crate::takeover_marker::bridge_version().into(),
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
        let reads = || -> Result<usize, String> { Ok(4) };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &reads, &now, K2Wait::real(&|| true));
        let (r, w, a) = h.steps();
        let (_, data) = r.apply(&plan()).unwrap();
        assert_eq!(super::super::hooks::session_sha_of(&data), Some("d".repeat(64).as_str()));
        assert_eq!(data["importRecord"]["result"], "received", "the receiver lane's ImportRecord::received()");
        assert!(!data.to_string().contains("kek\""), "names and counts only");
        let (detail, _) = w.apply(&plan()).unwrap();
        assert!(detail.contains("1 vault item"));
        // k2-still-running twice, retried, then written; the helper closed.
        assert_eq!(s.borrow().log, vec!["start", "write-vault", "write-vault", "write-vault", "close"]);
        let (detail, _) = a.apply(&plan()).unwrap();
        assert_eq!(detail, "K5's app reads its 4 handed-over item(s)");
        assert_eq!(a.place(), Place::BeforeStart, "after release-home, before K5's daemon starts");
        assert_eq!(*deleted.borrow(), 0);
    }

    /// The bite (receiver round 2: the helper checks only access lists): an
    /// item K5's app can't read fails the step, so the takeover undoes and
    /// the sweep runs (uncommitted).
    #[test]
    fn an_item_the_app_cant_read_fails_the_takeover_and_the_undo_sweeps() {
        let spawn = || -> Result<Box<dyn HelperPipe>, String> { Err("unused".into()) };
        let swept = RefCell::new(0);
        let del = || -> Result<Vec<String>, String> {
            *swept.borrow_mut() += 1;
            Ok(vec!["dev.k5.connect.host-token/h1".into()])
        };
        let reads = || -> Result<usize, String> { Err("dev.k5.connect.host-token/h1: this program can't read it".into()) };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &reads, &now, K2Wait::real(&|| true));
        let (r, _, a) = h.steps();
        let e = a.apply(&plan()).unwrap_err();
        assert!(e.starts_with("K5's app can't read what the handover wrote for it: dev.k5.connect.host-token/h1"), "{e}");
        r.after_undo(&plan(), false).unwrap();
        assert_eq!(*swept.borrow(), 1);
        assert!(r.after_undo(&plan(), true).unwrap_err().contains("committed"), "the engine saw the marker: no sweep");
        assert_eq!(*swept.borrow(), 1);
    }

    fn handed_over(kc: &crate::k5_bridge::keychain::MemKeychain) {
        for (s, a) in [("v", "kek"), ("c", "session"), ("ht", "h1"), ("hp", "h1"), ("vo", "d1")] {
            kc.put_own(s, a, b"x");
        }
    }

    /// The Steward (receiver review): the undo's sweep passes
    /// `committed_in(real_home)` read at the delete, never a value read
    /// earlier. One sweep closure, called as the undo calls it: a commit
    /// that lands between two calls (the marker in the real `~/.k5`, or
    /// K5's import record `stored`) is seen by the next one. The bite
    /// (`scripts/test/k5-takeover-bites.sh`) passes `false` instead.
    #[test]
    fn the_sweep_reads_committed_in_at_the_delete() {
        use crate::k5_bridge::keychain::MemKeychain;
        use crate::k5_bridge::receive::K5Names;
        let names = K5Names { vault: "v".into(), connect: "c".into(), host_token: "ht".into(), host_password: "hp".into(), voice: "vo".into() };
        let real_home = std::env::temp_dir().join(format!("k5-sweep-{}", uuid::Uuid::new_v4()));
        let k5 = crate::paths::k5_home_in(&real_home);
        std::fs::create_dir_all(&k5).unwrap();
        let kc = MemKeychain::new();
        kc.put_own("other.service", "x", b"y");
        handed_over(&kc);
        let spawn = || -> Result<Box<dyn HelperPipe>, String> { Err("unused".into()) };
        let del = || sweep_after_undo(&kc, &names, &real_home, &|| Ok(()));
        let reads = || -> Result<usize, String> { Ok(0) };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &reads, &now, K2Wait::real(&|| true));
        let (r, _, _) = h.steps();
        // Committed (the marker) after the closure was made: refused.
        std::fs::write(k5.join(crate::takeover_marker::MARKER_FILE), b"{}").unwrap();
        assert!(r.after_undo(&plan(), false).unwrap_err().contains("committed"));
        assert_eq!(kc.len(), 6, "nothing swept after the commit");
        // Not committed: every item under K5's five names goes.
        std::fs::remove_file(k5.join(crate::takeover_marker::MARKER_FILE)).unwrap();
        r.after_undo(&plan(), false).unwrap();
        assert_eq!(kc.len(), 1, "every item under K5's five names went; another program's stays");
        assert!(kc.has("other.service", "x"));
        std::fs::remove_dir_all(&real_home).unwrap();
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
        let reads = || -> Result<usize, String> { Ok(0) };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &reads, &now, K2Wait::real(&|| true));
        let (r, w, a) = h.steps();
        assert!(r.apply(&plan()).unwrap_err().starts_with("k2-not-genuine"));
        assert_eq!(s.borrow().log, vec!["start", "abort"]);
        r.after_undo(&plan(), false).unwrap();
        w.after_undo(&plan(), false).unwrap();
        a.after_undo(&plan(), false).unwrap();
        assert_eq!(*deleted.borrow(), 1, "one sweep per undo");
    }

    /// K2's daemon that never exits: write-vault gives up after its wait
    /// and fails the step (the engine undoes).
    #[test]
    fn write_vault_gives_up_while_k2_still_runs() {
        let s = Rc::new(RefCell::new(Script { start: Some(Answer::Ok(received())), writes: vec![still(); 200], ..Default::default() }));
        let s2 = s.clone();
        let spawn = move || -> Result<Box<dyn HelperPipe>, String> { Ok(Box::new(Fake(s2.clone()))) };
        let del = || -> Result<Vec<String>, String> { Ok(Vec::new()) };
        let reads = || -> Result<usize, String> { Ok(0) };
        let now = || 1u64;
        let mut h = Handover::new(&spawn, &del, &reads, &now, K2Wait::real(&|| true));
        h.write_wait = Duration::from_millis(600);
        let (r, w, _) = h.steps();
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
        let reads = || -> Result<usize, String> { Ok(0) };
        let now = || 1u64;
        let h = Handover::new(&spawn, &del, &reads, &now, K2Wait::real(&|| true));
        let (_, w, _) = h.steps();
        assert!(w.apply(&plan()).unwrap_err().contains("isn't running"));
    }
}

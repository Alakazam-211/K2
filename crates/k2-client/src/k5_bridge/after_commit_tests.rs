//! After the commit (T39, T42, T36's K5 half): stored once, the re-key
//! retried until done, the retires only after it, the secret on stdin.

use std::sync::Mutex;

use super::*;
use crate::k5_bridge::import_record::{self, ImportRecord};
use crate::k5_bridge::receive::{Host, Received};

/// (next sequence, the commit lines (id, sequence), the re-key line's).
type FakeChain = (u64, Vec<(String, u64)>, Option<u64>);

#[derive(Default)]
struct Fake {
    committed: bool,
    rekey_fails: Mutex<u32>,
    rekeys: Mutex<u32>,
    audits: Mutex<u32>,
    /// The vault's audit chain: (next sequence, the commit lines (id,
    /// sequence), the re-key line's). `no_vault`: none on this computer.
    chain: Mutex<FakeChain>,
    no_vault: bool,
    /// This commit's id (the marker's).
    commit_id: Mutex<String>,
    /// The chain read fails (closed, or tamper).
    chain_err: bool,
    k2: Option<K2Programs>,
    secret: Option<[u8; 32]>,
    /// mode -> result
    answer: Mutex<Vec<(String, &'static str)>>,
    ran: Mutex<Vec<(String, String, [u8; 32])>>,
    forgot: Mutex<bool>,
}

impl System for Fake {
    fn committed(&self) -> bool {
        self.committed
    }
    fn commit_id(&self) -> Result<String, String> {
        Ok(self.commit_id.lock().unwrap().clone())
    }
    fn chain(&self, id: &str) -> Result<Option<Chain>, String> {
        if self.chain_err {
            return Err("vault_tamper: the audit log doesn't end where the vault header says".into());
        }
        if self.no_vault {
            return Ok(None);
        }
        let c = self.chain.lock().unwrap();
        let commit = c.1.iter().filter(|(i, _)| i == id).map(|(_, s)| *s).max();
        Ok(Some(Chain { commit, rekey: c.2 }))
    }
    fn add_commit_line(&self, id: &str) -> Result<(), String> {
        *self.audits.lock().unwrap() += 1;
        let mut c = self.chain.lock().unwrap();
        c.0 += 1;
        let seq = c.0;
        c.1.push((id.to_string(), seq));
        Ok(())
    }
    fn rekey(&self) -> Result<(), String> {
        *self.rekeys.lock().unwrap() += 1;
        let mut f = self.rekey_fails.lock().unwrap();
        if *f > 0 {
            *f -= 1;
            return Err("stopped".into());
        }
        let mut c = self.chain.lock().unwrap();
        c.0 += 1;
        c.2 = Some(c.0);
        Ok(())
    }
    fn k2_programs(&self) -> Option<K2Programs> {
        self.k2.clone()
    }
    fn retire_secret(&self) -> Result<Option<zeroize::Zeroizing<[u8; 32]>>, String> {
        Ok(self.secret.map(zeroize::Zeroizing::new))
    }
    fn run_retire(&self, program: &Path, arg: &str, secret: &[u8; 32]) -> Result<serde_json::Value, String> {
        self.ran.lock().unwrap().push((program.display().to_string(), arg.to_string(), *secret));
        let r = self.answer.lock().unwrap().iter().find(|(m, _)| m == arg).map(|(_, r)| *r).unwrap_or("ok");
        Ok(serde_json::json!({"mode": &arg[2..], "result": r, "deleted": ["x/y"]}))
    }
    fn forget_retire_secret(&self) -> Result<(), String> {
        *self.forgot.lock().unwrap() = true;
        Ok(())
    }
    fn now(&self) -> u64 {
        42
    }
}

fn k5_home() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-after-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn received(vault: bool) -> ImportRecord {
    let got = Received {
        from_version: crate::takeover_marker::bridge_version().into(),
        hosts: vec![Host { host_id: "a".into(), origin: "https://lab.k2.dev:443".into(), secure: true, server_id: None, has_token: true, has_password: false }],
        written: vec!["dev.k5.connect.account/session".into()],
        vault,
        session_sha256: None,
        k2_version: crate::takeover_marker::bridge_version().into(),
        k2_cdhash: "00".into(),
    };
    ImportRecord::received(&got, 1)
}

fn k2() -> Option<K2Programs> {
    Some(K2Programs::in_bundle(Path::new("/Applications/K2.app")))
}

#[test]
fn nothing_before_the_commit_and_nothing_without_a_record() {
    let home = k5_home();
    let f = Fake { k2: k2(), secret: Some([7; 32]), ..Default::default() };
    assert_eq!(run(&home, &f).unwrap(), None);
    import_record::write(&home, &received(true)).unwrap();
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.result, "received", "not committed: nothing changes");
    assert_eq!(*f.rekeys.lock().unwrap(), 0);
    assert!(f.ran.lock().unwrap().is_empty());
    assert!(!crate::k5_bridge::records::import_stored(&home));
}

/// T42: a re-key that fails stays pending, is asked again at each start,
/// and the retires don't run until it is done. T39: one commit line.
#[test]
fn t42_rekey_retried_until_done_then_the_retires() {
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, rekey_fails: Mutex::new(2), k2: k2(), secret: Some([7; 32]), ..Default::default() };
    for start in 1..=2 {
        let rec = run(&home, &f).unwrap().unwrap();
        assert_eq!(rec.result, "received", "not stored until the re-key is done");
        assert!(!crate::k5_bridge::records::import_stored(&home));
        assert_eq!(rec.rekey, "pending", "start {start}");
        assert_eq!(rec.rekey_error.as_deref(), Some("stopped"));
        assert_eq!(rec.k2_copies, "pending");
        assert!(f.ran.lock().unwrap().is_empty(), "no retire while the re-key is pending");
    }
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.rekey, "done");
    assert_eq!(rec.result, "stored");
    assert!(crate::k5_bridge::records::import_stored(&home), "K2's reader sees stored");
    assert_eq!(rec.k2_copies, "removed");
    assert!(rec.local_server.moved && rec.local_server.at == Some(42));
    assert_eq!(*f.audits.lock().unwrap(), 1, "one commit line");
    let ran = f.ran.lock().unwrap().clone();
    assert_eq!(ran.len(), 2);
    assert!(ran[0].0.ends_with("K2 Daemon.app/Contents/MacOS/k2-daemon") && ran[0].1 == "--retire-k2-vault-keys");
    assert!(ran[1].0.ends_with("K2.app/Contents/MacOS/k2") && ran[1].1 == "--retire-k2-app-items");
    assert!(ran.iter().all(|r| r.2 == [7; 32]));
    assert!(*f.forgot.lock().unwrap(), "the secret goes after both retires");
    assert_eq!(rec.retires.len(), 2);
    // A later start does nothing more.
    let before = *f.rekeys.lock().unwrap();
    run(&home, &f).unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), before);
    assert_eq!(f.ran.lock().unwrap().len(), 2);
}

#[test]
fn a_refused_retire_leaves_the_copies_and_keeps_the_secret_for_the_next_start() {
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    f.answer.lock().unwrap().push(("--retire-k2-vault-keys".into(), "refused"));
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.k2_copies, "left");
    assert_eq!(f.ran.lock().unwrap().len(), 1, "the app mode waits for the vault mode");
    assert!(!*f.forgot.lock().unwrap());
    f.answer.lock().unwrap().clear();
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.k2_copies, "removed", "retried while K2.app is there");
}

#[test]
fn k2_gone_or_no_vault_key() {
    // K2.app gone first: left, nothing run.
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, secret: Some([7; 32]), ..Default::default() };
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.k2_copies, "left");
    assert!(f.ran.lock().unwrap().is_empty());
    // No vault key came over: the vault here is still re-keyed (facts, not
    // the record), and only the app mode runs.
    let home = k5_home();
    import_record::write(&home, &received(false)).unwrap();
    let f = Fake { committed: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.rekey, "none");
    assert_eq!(*f.rekeys.lock().unwrap(), 1);
    let ran = f.ran.lock().unwrap().clone();
    assert_eq!(ran.len(), 1);
    assert_eq!(ran[0].1, "--retire-k2-app-items");
}

/// M2: the re-key is decided from the vault's audit chain, never from
/// the record (a same-user file): a deleted record, or one edited to say
/// no key came over or the re-key is done, still gets the re-key.
#[test]
fn m2_the_rekey_runs_whatever_the_record_says() {
    // No record at all.
    let home = k5_home();
    let f = Fake { committed: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    assert_eq!(run(&home, &f).unwrap(), None);
    assert_eq!(*f.rekeys.lock().unwrap(), 1, "re-keyed with no record");
    assert_eq!(*f.audits.lock().unwrap(), 1, "the commit line written from the marker");
    assert!(f.ran.lock().unwrap().is_empty(), "no record: K2's copies are left, never retired blind");
    // A record edited to say no key came over and the re-key is done.
    let home = k5_home();
    let mut rec = received(true);
    rec.vault_key = false;
    rec.rekey = "done".into();
    import_record::write(&home, &rec).unwrap();
    let f = Fake { committed: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    run(&home, &f).unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), 1, "re-keyed though the record said done");
    // A record that says failed.
    let home = k5_home();
    let mut rec = received(true);
    rec.result = "failed".into();
    import_record::write(&home, &rec).unwrap();
    let f = Fake { committed: true, ..Default::default() };
    run(&home, &f).unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), 1, "re-keyed though the record said failed");
    // Once the chain shows the re-key after the commit line: never again.
    run(&home, &f).unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), 1);
    // A later commit line (a second switch) asks for a new re-key.
    *f.commit_id.lock().unwrap() = "marker:second".into();
    run(&home, &f).unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), 2);
}

#[test]
fn no_vault_here_means_nothing_to_rekey() {
    let home = k5_home();
    import_record::write(&home, &received(false)).unwrap();
    let f = Fake { committed: true, no_vault: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), 0);
    assert_eq!(rec.result, "stored");
    assert_eq!(rec.k2_copies, "removed");
}


/// K5 runs K2's modes by the words K2 0.46.20's binaries take.
#[cfg(k2_bridge_serve)]
#[test]
fn the_retire_words_are_k2s() {
    assert_eq!(RETIRE_VAULT_ARG, crate::k5_bridge::retire::VAULT_MODE_ARG);
    assert_eq!(RETIRE_APP_ARG, crate::k5_bridge::retire::APP_MODE_ARG);
}

/// The audit read refused (the vault closed, or a row that fails its MAC):
/// no re-key decision, no stored flip, no retires.
#[test]
fn a_refused_chain_read_stops_before_the_retires() {
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, chain_err: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    let e = run(&home, &f).expect_err("stops");
    assert!(e.contains("vault_tamper"), "{e}");
    assert_eq!(*f.rekeys.lock().unwrap(), 0);
    assert!(f.ran.lock().unwrap().is_empty(), "no retire");
    assert!(!crate::k5_bridge::records::import_stored(&home));
}

/// A commit line and re-key from an earlier switch never count for this
/// one: the line is anchored to this commit's marker.
#[test]
fn an_earlier_switchs_lines_dont_count() {
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    *f.commit_id.lock().unwrap() = "marker:first".into();
    f.add_commit_line("marker:first").unwrap();
    f.rekey().unwrap();
    *f.rekeys.lock().unwrap() = 0;
    *f.commit_id.lock().unwrap() = "marker:now".into();
    run(&home, &f).unwrap();
    assert_eq!(*f.rekeys.lock().unwrap(), 1, "this switch's key is re-keyed");
}

/// Rosson 12-05: K5's cleanup of K2's old copies asks nobody. It runs
/// only once K5 confirmed everything arrived (the re-key in the vault's
/// own chain, then `stored`: see `t42_` and `a_refused_chain_read_`), and
/// when K2's checks refuse, nothing is deleted and K5 says so plainly.
#[test]
fn rosson_1205_the_cleanup_asks_nobody_and_says_plainly_when_it_couldnt() {
    let src = include_str!("after_commit.rs");
    for ask in ["local_auth", "person::", "windows_presence", "check_login_password", "confirm("] {
        assert!(!src.contains(ask), "K5's cleanup asks the person ({ask})");
    }
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, k2: k2(), secret: Some([7; 32]), ..Default::default() };
    f.answer.lock().unwrap().push(("--retire-k2-vault-keys".into(), "refused"));
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.k2_copies, "left");
    let notice = import_record::copies_notice(&rec).expect("K5 says so");
    assert!(notice.contains("nothing was removed"), "{notice}");
    f.answer.lock().unwrap().clear();
    let rec = run(&home, &f).unwrap().unwrap();
    assert_eq!(rec.k2_copies, "removed");
    assert_eq!(import_record::copies_notice(&rec), None, "nothing to say once they're gone");
    // K2.app gone before K5 could run its retire modes: said plainly too.
    let home = k5_home();
    import_record::write(&home, &received(true)).unwrap();
    let f = Fake { committed: true, secret: Some([7; 32]), ..Default::default() };
    let rec = run(&home, &f).unwrap().unwrap();
    assert!(import_record::copies_notice(&rec).is_some_and(|n| n.contains("K2 was removed")));
}

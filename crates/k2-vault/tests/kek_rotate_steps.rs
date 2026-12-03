//! A box key change stopped at any step leaves a vault that opens with
//! exactly one key (Kessel Steward ruling, 0.46.20): never none, never two.
//!
//! In process (fake store): the rotation stops after each step as if the
//! process ended, then the vault is opened again. Across processes (file
//! store): a child process runs the rotation and ends itself with
//! `abort()` at each step, then this process opens the vault.

use std::path::Path;
use std::sync::Arc;

use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::hosts::Origin;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::keystore::file::FileKeyStore;
use k2_vault::keystore::keeper::fake::FakeHelper;
use k2_vault::keystore::keeper::KeeperKeyStore;
use k2_vault::keystore::KeyStore;
use k2_vault::vault::{RotateStep, ROTATION_SETTLED_NOTE};
use k2_vault::*;

const SENTINEL: &str = "k2test_ROTATE_7c1d9e2f4a6b8c0d1e3f";
const CHILD_DIR: &str = "VAULT_ROTATE_TEST_CHILD_DIR";
const CHILD_STEP: &str = "VAULT_ROTATE_TEST_CHILD_STEP";

fn opts() -> OpenOptions {
    OpenOptions { kdf: KdfCost::Floor }
}

fn open_with(dir: &Path, ks: Arc<dyn KeyStore>) -> Result<LocalVault> {
    LocalVault::open(dir.join("vault"), ks, opts())
}

fn put_secret(v: &LocalVault) {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace("ws1"), "A", Kind::ApiKey);
    r.hosts = vec!["api.stripe.com".into()];
    v.put(r, SecretBytes::from_slice(SENTINEL.as_bytes()), &Actor::Owner).expect("put");
}

fn assert_secret_reads(v: &LocalVault) {
    let origin = Origin::parse_url("https://api.stripe.com/").expect("url").1;
    let r = v
        .resolve(
            &Selector::user(Scope::workspace("ws1"), "A"),
            Use::Fetch(&origin),
            &Requester::Session { workspace_id: "ws1".into(), session_id: Some("sess-1".into()) },
        )
        .expect("the secret reads after the key change settled");
    assert_eq!(r.value.expose(), SENTINEL.as_bytes());
    assert_eq!(v.status().tamper, "ok", "tamper notes: {:?}", v.status());
}

fn side_rows(dir: &Path) -> i64 {
    let c = rusqlite::Connection::open(dir.join("vault/vault.db")).expect("db");
    c.query_row("SELECT COUNT(*) FROM kek_next_wrap", [], |r| r.get(0)).expect("count")
}

/// `key` must not open this vault (it is not live).
fn assert_not_live(dir: &Path, key: [u8; 32]) {
    let err = open_with(dir, Arc::new(FakeKeyStore::with_kek(key))).err().expect("a second key must not open the vault");
    assert_eq!(err.code, "vault_substituted");
}

/// The step at and after which vault.db is on the new key.
fn switched(step: RotateStep) -> bool {
    step == RotateStep::Switched
}

#[test]
fn a_rotation_stopped_at_each_step_opens_with_exactly_one_key() {
    for step in RotateStep::ALL {
        let t = TestDir::new("rot-steps");
        let ks = Arc::new(FakeKeyStore::new());
        let v = open_with(t.path(), ks.clone()).expect("open");
        put_secret(&v);
        let old = ks.keys().0.expect("current key");
        let mut new: Option<[u8; 32]> = None;
        let err = v
            .kek_rotate_steps("owner:test", &mut |s| {
                if s == RotateStep::Staged {
                    new = ks.keys().1;
                }
                s != step
            })
            .expect_err("the rotation stops at the step");
        assert!(err.hint.contains(&format!("{step:?}")), "{step:?}: {}", err.hint);
        let new = new.expect("the staged key");
        assert!(old != new);
        drop(v);

        let v = open_with(t.path(), ks.clone()).unwrap_or_else(|e| panic!("{step:?}: the vault must open: {} {}", e.code, e.hint));
        let (cur, next) = ks.keys();
        assert_eq!(next, None, "{step:?}: no staged key is left");
        let want = if switched(step) { new } else { old };
        assert_eq!(cur, Some(want), "{step:?}: the store holds the one live key");
        assert_eq!(side_rows(t.path()), 0, "{step:?}: no side wrap is left");
        assert!(v.info_notes().iter().any(|n| n == ROTATION_SETTLED_NOTE), "{step:?}: {:?}", v.info_notes());
        assert_secret_reads(&v);
        drop(v);
        assert_not_live(t.path(), if switched(step) { old } else { new });

        // The vault is usable: a full rotation after the settle works.
        let v = open_with(t.path(), ks.clone()).expect("reopen");
        v.kek_rotate(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect("a later rotation");
        drop(v);
        let v = open_with(t.path(), ks.clone()).expect("open after the later rotation");
        assert_eq!(ks.keys().1, None);
        assert!(ks.keys().0 != Some(want));
        assert_secret_reads(&v);
    }
}

#[test]
fn a_full_rotation_switches_to_the_new_key_and_retires_the_old() {
    let t = TestDir::new("rot-full");
    let ks = Arc::new(FakeKeyStore::new());
    let v = open_with(t.path(), ks.clone()).expect("open");
    put_secret(&v);
    let old = ks.keys().0.expect("key");
    let mut seen = vec![];
    v.kek_rotate_steps("owner:test", &mut |s| {
        seen.push(s);
        true
    })
    .expect("rotate");
    assert_eq!(seen, RotateStep::ALL.to_vec(), "every step runs, in order");
    // The live vault keeps working on the new key without a reopen.
    assert_secret_reads(&v);
    drop(v);
    let (cur, next) = ks.keys();
    assert_eq!(next, None);
    assert!(cur != Some(old));
    let v = open_with(t.path(), ks.clone()).expect("open on the new key");
    assert!(!v.info_notes().iter().any(|n| n == ROTATION_SETTLED_NOTE), "nothing to settle after a full rotation");
    assert_secret_reads(&v);
    drop(v);
    assert_not_live(t.path(), old);
}

/// The macOS Keychain commits in two writes (`kek`, then delete
/// `kek.next`): a stop between them leaves both items with the same key.
/// The open drops the copy.
#[test]
fn a_two_write_store_commit_stopped_between_writes_keeps_one_key() {
    let t = TestDir::new("rot-twowrite");
    let ks = Arc::new(FakeKeyStore::new());
    let v = open_with(t.path(), ks.clone()).expect("open");
    put_secret(&v);
    *ks.commit_keeps_next.lock() = true;
    v.kek_rotate(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect("rotate");
    drop(v);
    let (cur, next) = ks.keys();
    assert_eq!(cur, next, "the stop left the same key in both slots");
    *ks.commit_keeps_next.lock() = false;
    let v = open_with(t.path(), ks.clone()).expect("open");
    assert_eq!(ks.keys(), (cur, None));
    assert_secret_reads(&v);
}

/// A rotation refuses to stage over a key change that is still pending
/// (vault.db may already be wrapped to the staged key).
#[test]
fn a_pending_rotation_is_never_staged_over() {
    let t = TestDir::new("rot-pending");
    let ks = Arc::new(FakeKeyStore::new());
    let v = open_with(t.path(), ks.clone()).expect("open");
    put_secret(&v);
    let _ = v.kek_rotate_steps("owner:test", &mut |s| s != RotateStep::Switched).expect_err("stopped");
    let staged = ks.keys().1.expect("staged");
    let err = v.kek_rotate(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect_err("refused");
    assert_eq!(err.code, "kek_rotation_pending");
    assert_eq!(ks.keys().1, Some(staged), "the staged key is untouched");
    drop(v);
    let v = open_with(t.path(), ks.clone()).expect("open settles");
    assert_eq!(ks.keys(), (Some(staged), None));
    assert_secret_reads(&v);
}

/// The child half of the cross-process test: run only by
/// `a_process_ended_at_each_step_leaves_one_live_key`, which sets the env.
#[test]
#[ignore = "run as a child process by a_process_ended_at_each_step_leaves_one_live_key"]
fn child_rotates_then_ends_the_process() {
    let dir = std::env::var(CHILD_DIR).expect("child dir");
    let want = std::env::var(CHILD_STEP).expect("child step");
    let dir = Path::new(&dir);
    let ks: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(dir.join("key")));
    let v = open_with(dir, ks).expect("child open");
    let _ = v.kek_rotate_steps("owner:test", &mut |s| {
        if format!("{s:?}") == want {
            std::process::abort();
        }
        true
    });
    panic!("the child must have ended at {want}");
}

#[test]
fn a_process_ended_at_each_step_leaves_one_live_key() {
    let exe = std::env::current_exe().expect("test binary");
    for step in RotateStep::ALL {
        let t = TestDir::new("rot-proc");
        let ks: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(t.path().join("key")));
        let v = open_with(t.path(), ks.clone()).expect("open");
        put_secret(&v);
        drop(v);
        let old = std::fs::read(t.path().join("key/kek")).expect("kek file");
        let out = std::process::Command::new(&exe)
            .args(["child_rotates_then_ends_the_process", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(CHILD_DIR, t.path())
            .env(CHILD_STEP, format!("{step:?}"))
            .output()
            .expect("run child");
        assert!(!out.status.success(), "{step:?}: the child must end mid-rotation: {}", String::from_utf8_lossy(&out.stdout));
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(out.status.signal(), Some(libc::SIGABRT), "{step:?}: the child ended by abort: {:?}", out.status);
        }

        let v = open_with(t.path(), ks.clone()).unwrap_or_else(|e| panic!("{step:?}: the vault must open: {} {}", e.code, e.hint));
        assert!(!t.path().join("key/kek.next").exists(), "{step:?}: no staged key is left");
        let cur = std::fs::read(t.path().join("key/kek")).expect("one key");
        if switched(step) {
            assert!(cur != old, "{step:?}: the vault moved to the new key");
        } else {
            assert_eq!(cur, old, "{step:?}: the vault keeps its key");
        }
        assert_eq!(side_rows(t.path()), 0, "{step:?}: no side wrap is left");
        assert!(v.info_notes().iter().any(|n| n == ROTATION_SETTLED_NOTE), "{step:?}: {:?}", v.info_notes());
        assert_secret_reads(&v);
        drop(v);
        if switched(step) {
            let mut k = [0u8; 32];
            k.copy_from_slice(&old);
            assert_not_live(t.path(), k);
        }
    }
}

/// The root helper keeps the key a commit replaced (`kek.prev`). It goes
/// once the vault is on the new key with nothing pending: at the end of a
/// rotation, or at the next open's settle when that step didn't land. A
/// change still pending keeps it.
#[test]
fn a_finished_rotation_retires_the_old_key_and_a_pending_one_keeps_it() {
    let t = TestDir::new("rot-keeper");
    let helper: &'static FakeHelper = Box::leak(Box::new(FakeHelper::new(4)));
    let ks: Arc<dyn KeyStore> = Arc::new(KeeperKeyStore::new(helper));
    let v = open_with(t.path(), ks.clone()).expect("open");
    put_secret(&v);
    let k0 = (*helper.kek.lock()).expect("kek");

    // A finished rotation: the retired key is gone.
    v.kek_rotate(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect("rotate");
    assert_eq!(*helper.prev.lock(), None, "the retired key is dropped");
    let k1 = (*helper.kek.lock()).expect("kek");
    assert!(k1 != k0);

    // The helper can't drop it this time: the rotation still finishes, the
    // retired key stays and the vault says so.
    *helper.fail_abort.lock() = true;
    v.kek_rotate(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect("rotate");
    *helper.fail_abort.lock() = false;
    assert_eq!(*helper.prev.lock(), Some(k1));
    assert!(v.info_notes().iter().any(|n| n.contains("retired box key")), "{:?}", v.info_notes());
    let k2 = (*helper.kek.lock()).expect("kek");

    // A change pending (vault.db switched, the helper not committed yet)
    // keeps it.
    let _ = v.kek_rotate_steps("owner:test", &mut |s| s != RotateStep::Switched).expect_err("stopped");
    assert!(helper.next.lock().is_some(), "pending");
    assert_eq!(*helper.prev.lock(), Some(k1), "kept while a change is pending");
    drop(v);

    // The open finishes the change, then retires the replaced key.
    let v = open_with(t.path(), ks.clone()).expect("open settles");
    assert_eq!(*helper.next.lock(), None);
    assert_eq!(*helper.prev.lock(), None, "retired once the vault is on the new key");
    assert!((*helper.kek.lock()).expect("kek") != k2);
    assert_secret_reads(&v);
}

/// Two box key changes at once (two confirms of `kek rotate`, or one
/// racing K5's re-key after the handover) run one after the other: each
/// finishes, and the vault always opens with the key its store says. The
/// staged-step hook sleeps to make the two overlap.
#[test]
fn two_rotations_at_once_leave_the_vault_on_its_stores_key() {
    let t = TestDir::new("rot-race");
    let ks = Arc::new(FakeKeyStore::new());
    let v = Arc::new(open_with(t.path(), ks.clone()).expect("open"));
    put_secret(&v);
    let errors = parking_lot::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for who in 0..2 {
            let (v, errors) = (v.clone(), &errors);
            s.spawn(move || {
                for _ in 0..20 {
                    let mut at = |step: RotateStep| {
                        if step == RotateStep::Staged || step == RotateStep::Checked {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                        true
                    };
                    let r = if who == 0 { v.kek_rotate_steps("owner:test", &mut at) } else { v.rekey_as_system_steps("race-test", "race-test-line", &mut at) };
                    if let Err(e) = r {
                        errors.lock().push(format!("{}: {}", e.code, e.hint));
                    }
                }
            });
        }
    });
    assert!(errors.lock().is_empty(), "every change finished: {:?}", errors.lock());
    assert_secret_reads(&v);
    drop(v);
    let (cur, next) = ks.keys();
    assert_eq!(next, None, "nothing left staged");
    let v = open_with(t.path(), ks.clone()).unwrap_or_else(|e| panic!("the vault opens with its store's key: {} {}", e.code, e.hint));
    assert_eq!(ks.keys().0, cur);
    assert_secret_reads(&v);
}

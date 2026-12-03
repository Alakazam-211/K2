//! K5's re-key after the handover from K2 (handover PRD 6.9 step 12, 7.2,
//! 7.3; checklist C7; T35, T42): a vault opened with the key K2 handed
//! over is moved to a fresh key by the same crash-safe steps as an owner's
//! rotation.
//!
//! - Stopped at each step (and by ending a child process at each step),
//!   the next open finds exactly one live key, and asking again finishes
//!   the re-key (K5's daemon asks at every start until it is done).
//! - A lost store write at step 1 (the staged key) or step 3 (the commit)
//!   leaves a pair that opens the vault; the open or the retry finishes.
//! - Once done, K2's key no longer opens the vault, the generation is above
//!   the anchor K2 kept, and K2's retire probe (`probe_header`) says so:
//!   what `k2-daemon --retire-k2-vault-keys` checks before it deletes K2's
//!   copies (PRD 7.4 precondition 4).

use std::path::Path;
use std::sync::Arc;

use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::hosts::Origin;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::keystore::file::FileKeyStore;
use k2_vault::keystore::KeyStore;
use k2_vault::probe_header;
use k2_vault::vault::RotateStep;
use k2_vault::*;

const SENTINEL: &str = "k2test_HANDOVER_REKEY_2b4d6f8a0c1e";
const ACTOR: &str = "rekey-test";
const ACTION: &str = "rekey-test-line";
const CHILD_DIR: &str = "VAULT_HANDOVER_REKEY_CHILD_DIR";
const CHILD_STEP: &str = "VAULT_HANDOVER_REKEY_CHILD_STEP";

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
        .expect("the secret reads");
    assert_eq!(r.value.expose(), SENTINEL.as_bytes());
    assert_eq!(v.status().tamper, "ok", "tamper notes: {:?}", v.status());
}

/// A vault K2 made, and the key K2 hands over (K5's store starts with the
/// same bytes, as the helper wrote them).
fn k2s_vault(t: &TestDir) -> ([u8; 32], u64) {
    let k2 = Arc::new(FakeKeyStore::new());
    let v = open_with(t.path(), k2.clone()).expect("K2's vault");
    put_secret(&v);
    drop(v);
    let key = k2.keys().0.expect("K2's key");
    let (_, gen, opens) = probe_header(&t.path().join("vault"), &[&key[..]]).expect("probe");
    assert!(opens);
    (key, gen)
}

fn k2_key_opens(dir: &Path, key: &[u8; 32]) -> (u64, bool) {
    let (_, gen, opens) = probe_header(&dir.join("vault"), &[&key[..]]).expect("probe");
    (gen, opens)
}

#[test]
fn the_handover_rekey_moves_the_vault_off_k2s_key() {
    let t = TestDir::new("hrekey-full");
    let (k2_key, k2_gen) = k2s_vault(&t);
    let k5 = Arc::new(FakeKeyStore::with_kek(k2_key));
    let v = open_with(t.path(), k5.clone()).expect("K5 opens with the handed-over key");
    assert_secret_reads(&v);
    v.rekey_as_system(ACTOR, ACTION).expect("re-key");
    assert_secret_reads(&v);
    assert_eq!(v.audit_actions().last().map(String::as_str), Some(ACTION), "the caller's audit line");
    drop(v);
    let (cur, next) = k5.keys();
    assert_eq!(next, None);
    assert!(cur.is_some() && cur != Some(k2_key), "a fresh key");
    // What K2's retire mode checks: K2's key fails, the generation is above.
    let (gen, opens) = k2_key_opens(t.path(), &k2_key);
    assert!(!opens, "K2's key no longer opens the vault");
    assert!(gen > k2_gen, "the generation {gen} is above K2's {k2_gen}");
    let err = open_with(t.path(), Arc::new(FakeKeyStore::with_kek(k2_key))).err().expect("K2's key is dead");
    assert_eq!(err.code, "vault_substituted");
    let v = open_with(t.path(), k5.clone()).expect("K5 opens on its own key");
    assert_secret_reads(&v);
}

/// T35 / T42: stopped at each step; the next open settles to one live key,
/// and the retry (K5's next start) finishes the re-key.
#[test]
fn t35_t42_a_rekey_stopped_at_each_step_settles_then_finishes() {
    for step in RotateStep::ALL {
        let t = TestDir::new("hrekey-steps");
        let (k2_key, _) = k2s_vault(&t);
        let k5 = Arc::new(FakeKeyStore::with_kek(k2_key));
        let v = open_with(t.path(), k5.clone()).expect("open");
        let mut staged = None;
        let _ = v
            .rekey_as_system_steps(ACTOR, ACTION, &mut |s| {
                if s == RotateStep::Staged {
                    staged = k5.keys().1;
                }
                s != step
            })
            .expect_err("stopped");
        drop(v);
        let staged = staged.expect("staged");
        // Next start: the open settles first.
        let v = open_with(t.path(), k5.clone()).unwrap_or_else(|e| panic!("{step:?}: the vault must open: {} {}", e.code, e.hint));
        let (cur, next) = k5.keys();
        assert_eq!(next, None, "{step:?}");
        let switched = step == RotateStep::Switched;
        assert_eq!(cur, Some(if switched { staged } else { k2_key }), "{step:?}: one live key");
        assert_eq!(k2_key_opens(t.path(), &k2_key).1, !switched, "{step:?}");
        assert_secret_reads(&v);
        // Then the daemon asks again (a re-key after a finished switch
        // still moves to another fresh key; both leave K2's key dead).
        v.rekey_as_system(ACTOR, ACTION).expect("the retry finishes");
        assert_secret_reads(&v);
        drop(v);
        assert!(!k2_key_opens(t.path(), &k2_key).1, "{step:?}: K2's key is dead after the retry");
        let v = open_with(t.path(), k5.clone()).expect("reopen");
        assert_secret_reads(&v);
    }
}

/// T35: a store write lost at step 1 or step 3 leaves the previous pair
/// working, and the vault opens.
#[test]
fn t35_a_lost_store_write_leaves_a_pair_that_opens() {
    // Step 1: the staged key was never kept. The re-key fails cleanly; the
    // vault stays on K2's key; a later retry works.
    let t = TestDir::new("hrekey-lost1");
    let (k2_key, _) = k2s_vault(&t);
    let k5 = Arc::new(FakeKeyStore::with_kek(k2_key));
    let v = open_with(t.path(), k5.clone()).expect("open");
    *k5.lose_stage_write.lock() = true;
    let err = v.rekey_as_system(ACTOR, ACTION).expect_err("the store lost the staged key");
    assert!(err.hint.contains("lost the staged key"), "{}", err.hint);
    *k5.lose_stage_write.lock() = false;
    assert_secret_reads(&v);
    drop(v);
    assert_eq!(k5.keys(), (Some(k2_key), None));
    let v = open_with(t.path(), k5.clone()).expect("opens on the previous key");
    assert_secret_reads(&v);
    v.rekey_as_system(ACTOR, ACTION).expect("retry");
    drop(v);
    assert!(!k2_key_opens(t.path(), &k2_key).1);

    // Step 3: the commit's write was lost after the switch. The store
    // still has the old key current and the new one staged: the open
    // finishes the commit from the staged key.
    let t = TestDir::new("hrekey-lost3");
    let (k2_key, _) = k2s_vault(&t);
    let k5 = Arc::new(FakeKeyStore::with_kek(k2_key));
    let v = open_with(t.path(), k5.clone()).expect("open");
    *k5.lose_commit_write.lock() = true;
    v.rekey_as_system(ACTOR, ACTION).expect("the switch committed; the store write was lost");
    *k5.lose_commit_write.lock() = false;
    drop(v);
    let (cur, next) = k5.keys();
    assert_eq!(cur, Some(k2_key), "the lost write left the old key current");
    let staged = next.expect("and the new one staged");
    assert!(!k2_key_opens(t.path(), &k2_key).1, "vault.db is already on the new key");
    let v = open_with(t.path(), k5.clone()).expect("the open finishes the commit");
    assert_eq!(k5.keys(), (Some(staged), None));
    assert_secret_reads(&v);
}

/// The child half of the cross-process test.
#[test]
#[ignore = "run as a child process by a_process_ended_at_each_rekey_step_leaves_one_live_key"]
fn child_rekeys_then_ends_the_process() {
    let dir = std::env::var(CHILD_DIR).expect("child dir");
    let want = std::env::var(CHILD_STEP).expect("child step");
    let dir = Path::new(&dir);
    let ks: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(dir.join("key")));
    let v = open_with(dir, ks).expect("child open");
    let _ = v.rekey_as_system_steps(ACTOR, ACTION, &mut |s| {
        if format!("{s:?}") == want {
            std::process::abort();
        }
        true
    });
    panic!("the child must have ended at {want}");
}

/// T35 across processes: K5's daemon killed at each step of the re-key.
#[test]
fn a_process_ended_at_each_rekey_step_leaves_one_live_key() {
    let exe = std::env::current_exe().expect("test binary");
    for step in RotateStep::ALL {
        let t = TestDir::new("hrekey-proc");
        let ks: Arc<dyn KeyStore> = Arc::new(FileKeyStore::new(t.path().join("key")));
        let v = open_with(t.path(), ks.clone()).expect("open");
        put_secret(&v);
        drop(v);
        let old = std::fs::read(t.path().join("key/kek")).expect("kek file");
        let out = std::process::Command::new(&exe)
            .args(["child_rekeys_then_ends_the_process", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(CHILD_DIR, t.path())
            .env(CHILD_STEP, format!("{step:?}"))
            .output()
            .expect("run child");
        assert!(!out.status.success(), "{step:?}: the child must end mid-re-key: {}", String::from_utf8_lossy(&out.stdout));
        let v = open_with(t.path(), ks.clone()).unwrap_or_else(|e| panic!("{step:?}: the vault must open: {} {}", e.code, e.hint));
        assert!(!t.path().join("key/kek.next").exists(), "{step:?}: no staged key is left");
        let cur = std::fs::read(t.path().join("key/kek")).expect("one key");
        if step == RotateStep::Switched {
            assert!(cur != old, "{step:?}: on the new key");
        } else {
            assert_eq!(cur, old, "{step:?}: on the old key");
        }
        assert_secret_reads(&v);
        // The retry at this start finishes it.
        v.rekey_as_system(ACTOR, ACTION).expect("retry");
        drop(v);
        let mut k = [0u8; 32];
        k.copy_from_slice(&old);
        assert!(!k2_key_opens(t.path(), &k).1, "{step:?}: the old key is dead after the retry");
    }
}

/// K5's after-commit decides "re-keyed" from the audit chain. A row
/// written straight into vault.db (a same-user program, no audit key)
/// never counts: the read is tamper and K5 stops, with no retires.
#[test]
fn a_planted_rekey_row_is_tamper_never_done() {
    let t = TestDir::new("rekey-planted");
    let v = open_with(t.path(), Arc::new(FakeKeyStore::new())).expect("open");
    put_secret(&v);
    v.audit_note(ACTION, &Actor::System(ACTOR.into()), "from K2 0.46.20").expect("commit line");
    let seqs = v.last_audit_seq(&[ACTION, "k5-handover-rekey"]).expect("verified read");
    assert!(seqs[0].is_some() && seqs[1].is_none(), "{seqs:?}");
    v.plant_audit_row_for_test("k5-handover-rekey");
    let e = v.last_audit_seq(&[ACTION, "k5-handover-rekey"]).expect_err("a planted row is refused");
    assert_eq!(e.code, "vault_tamper", "{} {}", e.code, e.hint);
}

/// An earlier row rewritten into a re-key line (its MAC kept, the chain's
/// end untouched) is tamper too: every row's MAC is checked on the read.
#[test]
fn a_rewritten_row_is_tamper_never_done() {
    let t = TestDir::new("rekey-rewritten");
    let v = open_with(t.path(), Arc::new(FakeKeyStore::new())).expect("open");
    v.audit_note("an-early-line", &Actor::System(ACTOR.into()), "x").expect("line");
    put_secret(&v);
    v.audit_note(ACTION, &Actor::System(ACTOR.into()), "from K2 0.46.20").expect("commit line");
    assert_eq!(v.last_audit_seq(&["k5-handover-rekey"]).expect("verified read"), vec![None]);
    v.rewrite_audit_action_for_test("an-early-line", "k5-handover-rekey");
    let e = v.last_audit_seq(&["k5-handover-rekey"]).expect_err("a rewritten row is refused");
    assert_eq!(e.code, "vault_tamper", "{} {}", e.code, e.hint);
}

/// The commit line carries its commit's id: a line from an earlier switch
/// never counts for this one.
#[test]
fn the_commit_line_is_this_commits() {
    let t = TestDir::new("rekey-commit-id");
    let v = open_with(t.path(), Arc::new(FakeKeyStore::new())).expect("open");
    v.audit_note(ACTION, &Actor::System(ACTOR.into()), "marker:first").expect("line");
    assert_eq!(v.last_audit_seq_for(&[(ACTION, Some("marker:now"))]).expect("read"), vec![None]);
    v.audit_note(ACTION, &Actor::System(ACTOR.into()), "marker:now").expect("line");
    let now = v.last_audit_seq_for(&[(ACTION, Some("marker:now")), (ACTION, None)]).expect("read");
    assert!(now[0].is_some() && now[0] == now[1], "{now:?}");
}

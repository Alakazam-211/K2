//! The Keychain key store against the fake keychain (no real keychain):
//! key items trust only the daemon, a key change never writes into an item
//! someone else made, and a list other than the one set stops the change
//! with the vault still on its key.

use std::path::PathBuf;
use std::sync::Arc;

use k2_core::keychain_exact::fake::{exact_acl, open_acl, FakeItems};
use k2_core::keychain_exact::{check_exact, ExactItems};
use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::hosts::Origin;
use k2_vault::{
    Actor, HumanProof, Kind, KeyStore, LocalVault, Namespace, OpenOptions, PutRequest, Requester, Scope, SecretBytes, SecretStore, Selector, Use,
};

use super::{KeychainKeyStore, SERVICE};

const SENTINEL: &str = "k2test_KEYCHAIN_ROTATE_51c0a7e9";

fn daemon() -> Vec<PathBuf> {
    vec![PathBuf::from("/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon")]
}

fn store(items: &Arc<FakeItems>) -> Arc<KeychainKeyStore> {
    Arc::new(KeychainKeyStore::with(items.clone() as Arc<dyn ExactItems>, daemon()))
}

fn open(t: &TestDir, ks: &Arc<KeychainKeyStore>) -> LocalVault {
    LocalVault::open(t.path().join("vault"), ks.clone() as Arc<dyn KeyStore>, OpenOptions { kdf: KdfCost::Floor }).expect("open vault")
}

fn put(v: &LocalVault) {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace("ws1"), "A", Kind::ApiKey);
    r.hosts = vec!["api.stripe.com".into()];
    v.put(r, SecretBytes::from_slice(SENTINEL.as_bytes()), &Actor::Owner).expect("put");
}

fn reads(v: &LocalVault) {
    let origin = Origin::parse_url("https://api.stripe.com/").expect("url").1;
    let r = v
        .resolve(
            &Selector::user(Scope::workspace("ws1"), "A"),
            Use::Fetch(&origin),
            &Requester::Session { workspace_id: "ws1".into(), session_id: Some("s".into()) },
        )
        .expect("resolve");
    assert_eq!(r.value.expose(), SENTINEL.as_bytes());
    assert_eq!(v.status().tamper, "ok");
}

fn confirmed() -> HumanProof {
    HumanProof::Confirmed { method: "t".into() }
}

fn kek(items: &FakeItems) -> Vec<u8> {
    items.get(SERVICE, "kek").expect("kek item").data
}

#[test]
fn key_items_trust_only_the_daemon() {
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let t = TestDir::new("kc-acl");
    let v = open(&t, &ks);
    put(&v);
    v.kek_rotate(&Actor::Owner, &confirmed()).expect("rotate");
    let trusted = items.trusted(&daemon()).expect("trusted");
    check_exact(&items.get(SERVICE, "kek").expect("kek").acl, &trusted).expect("kek trusts only the daemon");
    assert!(items.get(SERVICE, "kek.next").is_none());
    drop(v);
    reads(&open(&t, &ks));
}

#[test]
fn an_open_item_left_at_the_staged_name_is_replaced_not_written_into() {
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let t = TestDir::new("kc-preopen");
    let v = open(&t, &ks);
    put(&v);
    drop(v);
    // Pre-created with an open list (and the vault opens past it).
    items.put(SERVICE, "kek.next", b"0123456789abcdef0123456789abcdef", open_acl());
    let v = open(&t, &ks);
    assert!(items.get(SERVICE, "kek.next").is_none(), "the open settles: the stray staged item goes");
    items.put(SERVICE, "kek.next", b"0123456789abcdef0123456789abcdef", open_acl());
    let err = v.kek_rotate(&Actor::Owner, &confirmed()).expect_err("a pending change is never staged over");
    assert_eq!(err.code, "kek_rotation_pending");
    drop(v);
    let v = open(&t, &ks);
    v.kek_rotate(&Actor::Owner, &confirmed()).expect("rotate after the settle");
    let trusted = items.trusted(&daemon()).expect("trusted");
    check_exact(&items.get(SERVICE, "kek").expect("kek").acl, &trusted).expect("exact");
    drop(v);
    reads(&open(&t, &ks));
}

#[test]
fn a_program_that_keeps_an_open_item_at_the_staged_name_stops_the_change() {
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let t = TestDir::new("kc-squat");
    let v = open(&t, &ks);
    put(&v);
    let old = kek(&items);
    // Another program re-creates an open `kek.next` as soon as it's deleted.
    items.squat.lock().expect("squat").push("kek.next".into());
    let err = v.kek_rotate(&Actor::Owner, &confirmed()).expect_err("refused");
    assert_eq!(err.code, "keychain_item_held", "{}", err.hint);
    assert_eq!(items.get(SERVICE, "kek.next").expect("theirs").data, b"squatter", "no key went into their item");
    assert_eq!(kek(&items), old, "the vault keeps its key");
    drop(v);
    let v = open(&t, &ks);
    reads(&v);
    assert_eq!(kek(&items), old);
}

#[test]
fn a_keychain_that_keeps_another_list_stops_the_change() {
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let t = TestDir::new("kc-mismatch");
    let v = open(&t, &ks);
    put(&v);
    let old = kek(&items);
    *items.add_stores.lock().expect("hook") = Some(open_acl());
    let err = v.kek_rotate(&Actor::Owner, &confirmed()).expect_err("refused");
    assert_eq!(err.code, "keychain_access_mismatch", "{}", err.hint);
    assert!(items.get(SERVICE, "kek.next").is_none(), "the item with the wrong list is gone");
    assert_eq!(kek(&items), old, "the vault keeps its key");
    *items.add_stores.lock().expect("hook") = None;
    drop(v);
    let v = open(&t, &ks);
    reads(&v);
    assert_eq!(kek(&items), old);
}

#[test]
fn a_commit_the_keychain_refuses_leaves_the_vault_on_its_one_live_key() {
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let t = TestDir::new("kc-commit");
    let v = open(&t, &ks);
    put(&v);
    let old = kek(&items);
    // Stop just before the store commit, then make the commit fail: an open
    // `kek` keeps coming back.
    let _ = v.kek_rotate_steps("owner:test", &mut |s| s != k2_vault::vault::RotateStep::Switched).expect_err("stopped");
    let staged = items.get(SERVICE, "kek.next").expect("staged").data;
    items.squat.lock().expect("squat").push("kek".into());
    drop(v);
    let v = open(&t, &ks);
    reads(&v);
    assert_eq!(items.get(SERVICE, "kek.next").expect("still staged").data, staged, "the vault opened with the staged key, the only one that opens it");
    assert!(kek(&items) != old);
    // Once the item is free, the next open finishes the change.
    items.squat.lock().expect("squat").clear();
    drop(v);
    let v = open(&t, &ks);
    reads(&v);
    assert_eq!(kek(&items), staged);
    assert!(items.get(SERVICE, "kek.next").is_none());
    let trusted = items.trusted(&daemon()).expect("trusted");
    check_exact(&items.get(SERVICE, "kek").expect("kek").acl, &trusted).expect("exact");
    assert_eq!(exact_acl(&trusted), items.get(SERVICE, "kek").expect("kek").acl);
}

/// An open narrows a 0.46.x key item (any list but the daemon's). If the
/// rewrite's add or check fails, the key that just opened vault.db goes
/// back at its name: the vault opens again on the same key.
#[test]
fn a_failed_narrowing_never_loses_the_box_key() {
    for hook in ["add", "check"] {
        let t = TestDir::new("kc-narrow");
        let items = Arc::new(FakeItems::new());
        let ks = store(&items);
        let v = open(&t, &ks);
        put(&v);
        drop(v);
        let key = kek(&items);
        items.put(SERVICE, "kek", &key, open_acl());
        if hook == "add" {
            items.fail_add.lock().unwrap().push("kek".into());
        } else {
            items.garble_add.lock().unwrap().push("kek".into());
        }
        let v = open(&t, &ks);
        assert_eq!(kek(&items), key, "{hook}: the same key, still there");
        check_exact(&items.get(SERVICE, "kek").unwrap().acl, &items.trusted(&daemon()).unwrap()).unwrap_or_else(|e| panic!("{hook}: {e}"));
        reads(&v);
        drop(v);
        let v = open(&t, &ks);
        reads(&v);
    }
}

/// A kill or power loss between the narrowing's delete and its add (a
/// 0.46.x item on its first open): the key item is gone, the backup item
/// written first holds the key, and the next open restores it from there.
#[test]
fn a_stop_between_the_delete_and_the_add_loses_nothing() {
    let t = TestDir::new("kc-stop");
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let v = open(&t, &ks);
    put(&v);
    drop(v);
    let key = kek(&items);
    items.put(SERVICE, "kek", &key, open_acl());
    items.stop_at_add.lock().unwrap().push("kek".into());
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open(&t, &ks)));
    assert!(stopped.is_err(), "the open stopped mid-rewrite");
    assert!(items.get(SERVICE, "kek").is_none(), "stopped after the delete: no key item");
    assert_eq!(items.get(SERVICE, "kek.backup").expect("the backup item").data, key);
    // The next start (a new process: a new store over the same keychain).
    let v = open(&t, &store(&items));
    reads(&v);
    assert_eq!(kek(&items), key, "the key is back at its name");
    check_exact(&items.get(SERVICE, "kek").unwrap().acl, &items.trusted(&daemon()).unwrap()).expect("narrow");
    assert!(items.get(SERVICE, "kek.backup").is_none(), "the backup is gone once the key is back");
    assert!(v.info_notes().iter().any(|n| n.contains("backup item")), "{:?}", v.info_notes());
}

/// A backup item another program planted (the key item missing) is never
/// used: vault.db's header doesn't verify under it.
#[test]
fn a_planted_backup_is_never_used() {
    let t = TestDir::new("kc-planted-backup");
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let v = open(&t, &ks);
    put(&v);
    drop(v);
    let _ = items.delete(SERVICE, "kek");
    items.put(SERVICE, "kek.backup", &[9u8; 32], exact_acl(&items.trusted(&daemon()).unwrap()));
    let Err(e) = LocalVault::open(t.path().join("vault"), ks.clone() as Arc<dyn KeyStore>, OpenOptions { kdf: KdfCost::Floor }) else {
        panic!("opened with a planted backup key");
    };
    assert_eq!(e.code, "vault_key_missing", "{}", e.hint);
    assert!(items.get(SERVICE, "kek").is_none(), "the planted key was never made current");
}

/// Every put-back fails: the key stays in the backup item, the open says so
/// as tamper (not "the next start tries again"), and the next open
/// restores it from the backup.
#[test]
fn a_lost_put_back_is_tamper_and_the_backup_restores() {
    let t = TestDir::new("kc-lost");
    let items = Arc::new(FakeItems::new());
    let ks = store(&items);
    let v = open(&t, &ks);
    put(&v);
    drop(v);
    let key = kek(&items);
    items.put(SERVICE, "kek", &key, open_acl());
    items.fail_add.lock().unwrap().extend(std::iter::repeat_n("kek".to_string(), 8));
    let v = open(&t, &ks);
    assert!(v.tamper_notes().iter().any(|n| n.contains("backup item holds the key")), "{:?}", v.tamper_notes());
    drop(v);
    items.fail_add.lock().unwrap().clear();
    assert!(items.get(SERVICE, "kek").is_none());
    let v = open(&t, &store(&items));
    reads(&v);
    assert_eq!(kek(&items), key);
    assert!(items.get(SERVICE, "kek.backup").is_none());
}

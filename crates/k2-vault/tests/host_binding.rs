//! vault-ssh-passport item 5: an ssh key's host binding, the vault side.
//! Any host by default; narrowing is managing, widening is loosening; the
//! row is bound to its audit entry (removed or replayed outside K2: it
//! signs for no host); rekey keeps it.

use std::sync::Arc;

use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::keystore::KeyStore;
use k2_vault::ssh_agent::testkeys;
use k2_vault::vault::HostBinding;
use k2_vault::*;

fn vault() -> (TestDir, LocalVault) {
    let t = TestDir::new("hosts");
    let ks = Arc::new(FakeKeyStore::new());
    let v = LocalVault::open(t.path().join("vault"), ks as Arc<dyn KeyStore>, OpenOptions { kdf: KdfCost::Floor }).expect("open vault");
    (t, v)
}

fn agent(ws: &str) -> Actor {
    Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("s".into()), shell: false, vault_manage: false })
}

fn put_key(v: &LocalVault, ws: &str, by: &Actor) -> SecretMeta {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws), "FLEET", Kind::SshKey);
    r.default_delivery = Some(Delivery::Agent);
    v.put(r, SecretBytes::from_slice(testkeys::ed25519().as_bytes()), by).expect("put").meta
}

fn hosts(h: &[&str]) -> Vec<String> {
    h.iter().map(|x| x.to_string()).collect()
}

#[test]
fn any_host_by_default_narrowing_is_managing_and_widening_is_loosening() {
    let (_t, v) = vault();
    let w = "ws-a";
    let m = put_key(&v, w, &Actor::Owner);
    let sel = Selector::Id(m.id.clone());
    assert_eq!(v.agent_hosts(&m.id).expect("hosts"), HostBinding::Any, "no binding: any host");
    // The agent narrows its workspace's key (a person's): allowed.
    let (_, b) = v.set_agent_hosts(&sel, hosts(&["build-*", "10.0.0.0/8"]), &agent(w)).expect("narrow");
    assert_eq!(b, HostBinding::Only(hosts(&["build-*", "10.0.0.0/8"])));
    assert_eq!(v.agent_hosts(&m.id).expect("hosts"), b);
    // Narrower still: allowed. Wider (a new pattern, or any host): the owner's.
    v.set_agent_hosts(&sel, hosts(&["build-*"]), &agent(w)).expect("narrower");
    let e = v.set_agent_hosts(&sel, hosts(&["build-*", "linux-*"]), &agent(w)).expect_err("wider is loosening");
    assert_eq!(e.status, 403, "{e:?}");
    let e = v.set_agent_hosts(&sel, vec![], &agent(w)).expect_err("any host is loosening");
    assert_eq!(e.status, 403, "{e:?}");
    v.set_agent_hosts(&sel, vec![], &Actor::Owner).expect("the owner widens");
    assert_eq!(v.agent_hosts(&m.id).expect("hosts"), HostBinding::Any);
    // Bad patterns are refused before anything is written.
    assert!(v.set_agent_hosts(&sel, hosts(&["a b"]), &Actor::Owner).is_err());
    let e = v.set_agent_hosts(&sel, (0..40).map(|i| format!("h{i}")).collect(), &Actor::Owner).expect_err("too many");
    assert_eq!(e.code, "too_many_hosts");
    // Another workspace's agent can't see it at all.
    assert_eq!(v.set_agent_hosts(&sel, hosts(&["x"]), &agent("ws-b")).expect_err("not its key").status, 404);
    // Not an ssh key: refused.
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(w), "API", Kind::ApiKey);
    r.hosts = vec!["api.example.com".into()];
    let api = v.put(r, SecretBytes::from_slice(b"k"), &Actor::Owner).expect("put").meta;
    assert_eq!(v.set_agent_hosts(&Selector::Id(api.id), hosts(&["x"]), &Actor::Owner).expect_err("kind").code, "hosts_not_for_kind");
}

#[test]
fn a_binding_removed_or_changed_outside_k2_signs_for_no_host() {
    let (t, v) = vault();
    let m = put_key(&v, "ws-a", &Actor::Owner);
    v.set_agent_hosts(&Selector::Id(m.id.clone()), hosts(&["build-*"]), &Actor::Owner).expect("bind");
    let db = rusqlite::Connection::open(t.path().join("vault").join("vault.db")).expect("db");
    // Changed: the MAC no longer holds.
    db.execute("UPDATE agent_hosts SET hosts = '*' WHERE secret_id = ?1", [&m.id]).expect("edit");
    assert_eq!(v.agent_hosts(&m.id).expect("hosts"), HostBinding::Untrusted);
    // Removed: the audit says a binding was set.
    db.execute("DELETE FROM agent_hosts WHERE secret_id = ?1", [&m.id]).expect("delete");
    assert_eq!(v.agent_hosts(&m.id).expect("hosts"), HostBinding::Untrusted, "never back to any host");
}

#[test]
fn rekey_keeps_the_binding() {
    let (_t, v) = vault();
    let m = put_key(&v, "ws-a", &Actor::Owner);
    v.set_agent_hosts(&Selector::Id(m.id.clone()), hosts(&["build-*"]), &Actor::Owner).expect("bind");
    v.rekey(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect("rekey");
    assert_eq!(v.agent_hosts(&m.id).expect("hosts"), HostBinding::Only(hosts(&["build-*"])));
}

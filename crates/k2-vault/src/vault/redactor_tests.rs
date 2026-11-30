//! The cached redactor never misses a value that changed while it was
//! being built, and every change to a secret's value goes through one of
//! the two places that drop the cache (`mutate_inner`, `rekey`).

use std::cell::RefCell;
use std::sync::Arc;

use crate::keystore::fake::FakeKeyStore;
use crate::{Actor, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};

use super::LocalVault;

thread_local! {
    /// Run once in `redactor()`, after its read and before it caches.
    pub(super) static BETWEEN_READ_AND_STORE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

fn vault() -> (crate::fsutil::TestDir, Arc<LocalVault>) {
    let dir = crate::fsutil::TestDir::new("redactor-gen");
    let ks: Arc<dyn crate::KeyStore> = Arc::new(FakeKeyStore::new());
    let v = LocalVault::open(dir.path().join("vault"), ks, crate::OpenOptions { kdf: crate::confirm::KdfCost::Floor }).expect("open vault");
    (dir, Arc::new(v))
}

fn put(v: &LocalVault, name: &str, value: &str) {
    let r = PutRequest::new(Namespace::User, Scope::server(), name, Kind::ApiKey);
    v.put(r, SecretBytes::from_slice(value.as_bytes()), &Actor::Owner).expect("put");
}

/// Bite: a secret set between the build's read and its store is redacted
/// by the next redact (the build it overtook is never cached).
#[test]
fn a_secret_set_while_the_redactor_is_being_built_is_redacted_next() {
    let (_dir, v) = vault();
    put(&v, "FIRST_KEY", "k2test-first-value-7c1a9e");
    let late = v.clone();
    BETWEEN_READ_AND_STORE.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || put(&late, "LATE_KEY", "k2test-late-value-3f8b20")));
    });
    let built = v.redactor();
    assert!(BETWEEN_READ_AND_STORE.with(|h| h.borrow().is_none()), "the pause ran");
    assert_eq!(built.redact_str("k2test-late-value-3f8b20"), "k2test-late-value-3f8b20", "the overtaken build read before the set");
    let next = v.redactor();
    assert_eq!(next.redact_str("a k2test-late-value-3f8b20 b"), "a [k2v:LATE_KEY] b", "the next redact covers the new secret");
    assert_eq!(next.redact_str("k2test-first-value-7c1a9e"), "[k2v:FIRST_KEY]");
}

/// The prod source of the vault (tests cut off).
fn sources() -> Vec<(&'static str, String)> {
    let cut = |s: &str| s.split("\n#[cfg(test)]").next().unwrap_or("").to_string();
    vec![
        ("vault.rs", cut(include_str!("../vault.rs"))),
        ("vault/agent_store.rs", cut(include_str!("agent_store.rs"))),
        ("vault/deliveries.rs", cut(include_str!("deliveries.rs"))),
        ("vault/handoff_store.rs", cut(include_str!("handoff_store.rs"))),
        ("vault/oauth_store.rs", cut(include_str!("oauth_store.rs"))),
        ("vault/person_given.rs", cut(include_str!("person_given.rs"))),
        ("vault/placement_store.rs", cut(include_str!("placement_store.rs"))),
    ]
}

/// The name of the function each line is in (`fn name` at 0 or 4 spaces).
fn functions(src: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = vec![];
    for line in src.lines() {
        let t = line.trim_start();
        let indent = line.len() - t.len();
        let head = t.trim_start_matches("pub(crate) ").trim_start_matches("pub ").trim_start_matches("async ");
        if (indent == 0 || indent == 4) && head.starts_with("fn ") {
            let name = head[3..].split(|c: char| c == '(' || c == '<').next().unwrap_or("").to_string();
            out.push((name, vec![]));
        }
        if let Some((_, body)) = out.last_mut() {
            body.push(line.to_string());
        }
    }
    out
}

fn writes_secret_rows(line: &str) -> bool {
    ["INSERT INTO secret ", "INSERT INTO secret_version ", "UPDATE secret ", "UPDATE secret_version ", "DELETE FROM secret ", "DELETE FROM secret_version "]
        .iter()
        .any(|w| line.contains(w))
}

/// Every value change drops the cached redactor: secrets' rows are written
/// only inside a transaction (`tx.`), every transaction that commits is in
/// a known function, and the two that write secrets' rows (`mutate_inner`,
/// whose closures every other write runs in, and `rekey`) bump the
/// redactor's generation.
#[test]
fn every_value_change_goes_through_a_redactor_bump() {
    const BUMPS: &[&str] = &["mutate_inner", "rekey"];
    const OTHER_COMMITS: &[&str] = &["flush_rollups_if_due", "rewrap_box", "switch_box_key", "adopt_with_identity"];
    let mut found_bumps = vec![];
    for (file, src) in sources() {
        let lines: Vec<&str> = src.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if !writes_secret_rows(l) {
                continue;
            }
            let call = lines[..=i].iter().rev().find(|p| p.contains(".execute(") || p.contains(".prepare(") || p.contains(".prepare_cached("));
            assert!(
                call.is_some_and(|c| c.contains("tx.")),
                "{file}:{}: a secret's row written outside a transaction: {l}",
                i + 1
            );
        }
        for (name, body) in functions(&src) {
            let text = body.join("\n");
            if text.contains(".commit()") {
                assert!(
                    BUMPS.contains(&name.as_str()) || OTHER_COMMITS.contains(&name.as_str()),
                    "{file}: fn {name} commits a transaction: it must drop the redactor (or be listed with a reason)"
                );
                if OTHER_COMMITS.contains(&name.as_str()) {
                    assert!(!body.iter().any(|l| writes_secret_rows(l)), "{file}: fn {name} writes a secret's row without a bump");
                }
            }
            if BUMPS.contains(&name.as_str()) {
                assert!(text.contains("redactor_gen.fetch_add("), "{file}: fn {name} must bump the redactor's generation");
                assert!(text.contains("*self.redactor.lock() = None"), "{file}: fn {name} must drop the cached redactor");
                found_bumps.push(name);
            }
        }
    }
    found_bumps.sort();
    assert_eq!(found_bumps, vec!["mutate_inner".to_string(), "rekey".to_string()], "the two bump points are where they were");
}

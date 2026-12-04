//! `compute:<ws>/*` and machines a pre-approved join link let in (0.47.1,
//! Steward S4): the star never covers one until the owner confirms it; a
//! grant that names the machine still does. Temp HOME, test DB and vault.

use std::collections::BTreeMap;

use k2_vault::{Actor, Consumer, Delivery, GrantRequest, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore, Selector};

use super::*;

fn grant(secret_id: &str, consumer: Consumer) {
    crate::vault::get()
        .expect("vault open")
        .grant(
            GrantRequest {
                selector: Selector::Id(secret_id.into()),
                consumer,
                delivery: Delivery::Env,
                env_name: Some("S4_ENV".into()),
                file_name: None,
                hosts_narrowed: None,
                expires_at: None,
                version: None,
            },
            &Actor::Owner,
        )
        .expect("owner grants");
}

#[test]
fn the_star_never_covers_an_unconfirmed_join_link_machine() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ws = format!("ws-s4-{}", uuid::Uuid::new_v4().simple());
    let vault = crate::vault::get().expect("vault open");
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(&ws), "S4_SECRET", Kind::ApiKey);
    r.delivery_ceiling = Some(Delivery::Env);
    let id = vault.put(r, SecretBytes::from_slice(b"k2test-s4-value-1234567890"), &Actor::Owner).expect("put").meta.id;
    grant(&id, Consumer::compute(&ws, "*"));
    let node = |id: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, id).expect("node")
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert_pending_node(&conn, "s4-n1", "s4-n1", "fp-s4-1", "pem", &BTreeMap::new(), "link:jl-1", "123456", 1).unwrap();
        store::confirm_node(&conn, "s4-n1", "link:jl-1 (pre-approved)", 2).unwrap();
    }
    assert!(covering(&ws, &node("s4-n1"), &id).is_none(), "the star doesn't cover an unconfirmed machine");
    assert!(!placeable(&ws, &node("s4-n1"), None, std::slice::from_ref(&id), false), "so no --any job with the secret goes there");
    // The owner confirms: the star covers it.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::owner_confirm_node(&conn, "s4-n1", "owner", 3).unwrap();
    }
    assert!(matches!(covering(&ws, &node("s4-n1"), &id), Some((_, Via::Star))), "confirmed: the star covers it");
    // A grant that names an unconfirmed machine still covers it.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert_pending_node(&conn, "s4-n2", "s4-n2", "fp-s4-2", "pem", &BTreeMap::new(), "link:jl-1", "123456", 1).unwrap();
        store::confirm_node(&conn, "s4-n2", "link:jl-1 (pre-approved)", 2).unwrap();
    }
    grant(&id, Consumer::compute(&ws, "s4-n2"));
    assert!(matches!(covering(&ws, &node("s4-n2"), &id), Some((_, Via::Node))), "named by the owner: covered");
}

//! vault-ssh-passport: `/cli/vault/ssh-key/*`. Temp HOME, the test vault
//! (fake key store) and the test DB; never the real home or keychain.

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use k2_vault::ssh_agent::testkeys;
use k2_vault::{Actor, AgentActor, Delivery, LocalVault, Requester, Selector, Use};
use serde_json::{json, Value};

use super::*;
use crate::test_support::with_temp_home;
use crate::vault::actor::{Channel, VaultCaller};

fn agent(ws: &str) -> VaultCaller {
    VaultCaller {
        actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("sess-1".into()), shell: false, vault_manage: false }),
        channel: Channel::Plain,
        session_id: Some("sess-1".into()),
    }
}

fn job(ws: &str) -> VaultCaller {
    let sid = format!("{}{}", crate::session_token::JOB_SID_PREFIX, uuid::Uuid::new_v4().simple());
    VaultCaller {
        actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some(sid.clone()), shell: false, vault_manage: false }),
        channel: Channel::Plain,
        session_id: Some(sid),
    }
}

/// Through the vault arm, as the dispatcher sends it.
fn call(v: &Arc<LocalVault>, path: &str, c: &VaultCaller, body: Value, params: HashMap<String, String>) -> (u16, Value, String) {
    let b = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
    let r = crate::vault_routes::handle_on(v, path, Ok(c.clone()), &b, &params, "test", None);
    let code: u16 = r.status[..3].parse().expect("status");
    let j: Value = serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json from {path}: {}", r.body));
    (code, j, r.body)
}

fn name_param(n: &str) -> HashMap<String, String> {
    [("name".to_string(), n.to_string())].into_iter().collect()
}

/// The PEM body lines of a private key (what must never be echoed).
fn body_lines(pem: &str) -> Vec<String> {
    pem.lines().filter(|l| !l.starts_with("-----") && l.len() >= 16).map(String::from).collect()
}

#[test]
fn new_makes_an_agent_only_key_and_answers_its_public_half() {
    with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let v = crate::vault::ensure_test_vault();
        let ws = uuid::Uuid::new_v4().to_string();
        let (st, j, raw) = call(&v, NEW, &agent(&ws), json!({ "name": "FLEET_KEY", "comment": "fleet@akzm" }), HashMap::new());
        assert_eq!(st, 200, "{raw}");
        let line = j["publicKey"].as_str().expect("public key");
        assert!(line.starts_with("ssh-ed25519 AAAA") && line.ends_with(" fleet@akzm"), "{line}");
        assert!(j["fingerprint"].as_str().expect("fp").starts_with("SHA256:"));
        assert!(!raw.contains("PRIVATE KEY"), "never the private key: {raw}");
        let m = v.meta(&Selector::Id(j["secret"]["id"].as_str().expect("id").into()), &Actor::Owner).expect("meta");
        assert_eq!((m.default_delivery, m.delivery_ceiling), (Delivery::Agent, Delivery::Agent));
        // Its own sessions sign with it; nobody, not even its own session,
        // gets it as a file.
        let own = Requester::Session { workspace_id: ws.clone(), session_id: Some("s".into()) };
        assert!(v.agent_identities_at_least(&own).expect("ids").iter().any(|i| i.name == "FLEET_KEY"));
        let e = v.resolve(&Selector::Id(m.id.clone()), Use::File, &own).err().expect("no file delivery");
        assert_eq!(e.status, 403, "{e:?}");
        // A value in new's body is refused (new makes it in the vault).
        let (st, j, _) = call(&v, NEW, &agent(&ws), json!({ "name": "X", "valueB64": "AAAA" }), HashMap::new());
        assert_eq!((st, j["error"]["code"].as_str()), (400, Some("value_not_taken")));
        // The same name again: refused, the first stays.
        let (st, j, _) = call(&v, NEW, &agent(&ws), json!({ "name": "FLEET_KEY" }), HashMap::new());
        assert_eq!((st, j["error"]["code"].as_str()), (409, Some("name_taken")));
        let (_, pubj, _) = call(&v, PUBLIC, &agent(&ws), Value::Null, name_param("FLEET_KEY"));
        assert_eq!(pubj["publicKey"].as_str(), Some(line), "public answers the same line");
    });
}

#[test]
fn import_test_signs_first_and_never_echoes_the_key() {
    with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let v = crate::vault::ensure_test_vault();
        let ws = uuid::Uuid::new_v4().to_string();
        let pem = testkeys::ed25519();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pem.as_bytes());
        let (st, j, raw) = call(&v, IMPORT, &agent(&ws), json!({ "name": "OLD_KEY", "valueB64": b64 }), HashMap::new());
        assert_eq!(st, 200, "{raw}");
        for l in body_lines(&pem) {
            assert!(!raw.contains(&l), "a PEM line in the answer");
        }
        let fp = j["fingerprint"].as_str().expect("fp").to_string();
        let parsed = k2_vault::ssh_agent::AgentKey::parse(pem.as_bytes()).expect("parse");
        assert_eq!(fp, parsed.fingerprint(), "the stored key is the file's key");
        // RSA PEM imports too (SHA-2 test sign).
        let rsa = base64::engine::general_purpose::STANDARD.encode(testkeys::rsa2048_pem().as_bytes());
        let (st, _, raw) = call(&v, IMPORT, &agent(&ws), json!({ "name": "RSA_KEY", "valueB64": rsa }), HashMap::new());
        assert_eq!(st, 200, "{raw}");
        // Not a key, or a type the agent can't serve: refused, nothing stored.
        for (name, bad) in [("JUNK", "not a key".to_string()), ("P256", testkeys::p256())] {
            let b = base64::engine::general_purpose::STANDARD.encode(bad.as_bytes());
            let (st, _, raw) = call(&v, IMPORT, &agent(&ws), json!({ "name": name, "valueB64": b }), HashMap::new());
            assert_eq!(st, 400, "{name}: {raw}");
            assert!(v.meta(&Selector::Name { namespace: k2_vault::Namespace::User, scope: k2_vault::Scope::workspace(&ws), name: name.into() }, &Actor::Owner).is_err(), "{name} not stored");
        }
        // A name in use is never overwritten.
        let other = base64::engine::general_purpose::STANDARD.encode(testkeys::ed25519().as_bytes());
        let (st, j, _) = call(&v, IMPORT, &agent(&ws), json!({ "name": "OLD_KEY", "valueB64": other }), HashMap::new());
        assert_eq!((st, j["error"]["code"].as_str()), (409, Some("name_taken")));
        let (_, again, _) = call(&v, PUBLIC, &agent(&ws), Value::Null, name_param("OLD_KEY"));
        assert_eq!(again["fingerprint"].as_str(), Some(fp.as_str()));
    });
}

#[test]
fn list_shows_fingerprints_and_last_use_and_only_the_callers_keys() {
    with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let v = crate::vault::ensure_test_vault();
        let (wa, wb) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        let (_, made, raw) = call(&v, NEW, &agent(&wa), json!({ "name": "A_KEY" }), HashMap::new());
        assert!(made["ok"].as_bool().unwrap_or(false), "{raw}");
        call(&v, NEW, &agent(&wb), json!({ "name": "B_KEY" }), HashMap::new());
        let (st, j, raw) = call(&v, LIST, &agent(&wa), Value::Null, HashMap::new());
        assert_eq!(st, 200, "{raw}");
        let keys = j["keys"].as_array().expect("keys");
        let names: Vec<&str> = keys.iter().filter_map(|k| k["name"].as_str()).collect();
        assert!(names.contains(&"A_KEY") && !names.contains(&"B_KEY"), "{names:?}");
        let a = keys.iter().find(|k| k["name"] == "A_KEY").expect("A_KEY");
        assert_eq!(a["fingerprint"], made["fingerprint"]);
        assert!(a["lastUse"].is_null(), "never used yet");
        assert_eq!(a["yours"], json!(true));
        // One signature, and the list says when and for whom.
        let id = made["secret"]["id"].as_str().expect("id").to_string();
        let who = Requester::Session { workspace_id: wa.clone(), session_id: Some("s1".into()) };
        let blob = v.agent_identities_at_least(&who).expect("ids").into_iter().find(|i| i.name == "A_KEY").expect("listed").public_blob;
        v.agent_sign(&id, &who, &blob, b"x", 0, Some("SHA256:hostkey")).expect("sign");
        v.flush_rollups();
        let (_, j, _) = call(&v, LIST, &agent(&wa), Value::Null, HashMap::new());
        let a = j["keys"].as_array().expect("keys").iter().find(|k| k["name"] == "A_KEY").cloned().expect("A_KEY");
        assert_eq!(a["lastUse"]["by"].as_str(), Some(format!("session:{wa}/s1").as_str()), "{a}");
        assert_eq!(a["lastUse"]["host"].as_str(), Some("ssh:SHA256:hostkey"));
        // B can't see A's key at all.
        let (st, _, _) = call(&v, PUBLIC, &agent(&wb), Value::Null, name_param("A_KEY"));
        assert_eq!(st, 404);
    });
}

#[test]
fn a_job_run_uses_keys_but_never_makes_them() {
    with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let v = crate::vault::ensure_test_vault();
        let ws = uuid::Uuid::new_v4().to_string();
        for (path, body) in [(NEW, json!({ "name": "J" })), (LIST, Value::Null)] {
            let (st, j, _) = call(&v, path, &job(&ws), body, HashMap::new());
            assert_eq!((st, j["error"]["code"].as_str()), (403, Some("job_use_only")), "{path}");
        }
    });
}

#[test]
fn the_routes_are_registered_post_only_where_they_change_things() {
    for p in ROUTES {
        assert!(crate::vault_routes::is_route(p), "{p}");
        assert!(crate::session_token::is_agent_verb(p), "{p} is an agent verb");
    }
    assert!(crate::vault_routes::is_post_route(NEW) && crate::vault_routes::is_post_route(IMPORT));
    assert!(!crate::vault_routes::is_post_route(LIST) && !crate::vault_routes::is_post_route(PUBLIC));
}

#[test]
fn bind_narrows_a_key_and_list_shows_its_hosts() {
    with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let v = crate::vault::ensure_test_vault();
        let ws = uuid::Uuid::new_v4().to_string();
        call(&v, NEW, &agent(&ws), json!({ "name": "RELAY" }), HashMap::new());
        let (st, j, raw) = call(&v, BIND, &agent(&ws), json!({ "name": "RELAY", "hosts": ["K2E-*", "51.81.0.0/16"] }), HashMap::new());
        assert_eq!(st, 200, "{raw}");
        assert_eq!(j["hosts"], json!(["k2e-*", "51.81.0.0/16"]), "stored normalized");
        let (_, l, _) = call(&v, LIST, &agent(&ws), Value::Null, HashMap::new());
        let k = l["keys"].as_array().expect("keys").iter().find(|k| k["name"] == "RELAY").cloned().expect("RELAY");
        assert_eq!(k["hosts"], json!(["k2e-*", "51.81.0.0/16"]));
        // Its own key (the agent made it): it may widen back to any host.
        let (st, j, raw) = call(&v, BIND, &agent(&ws), json!({ "name": "RELAY", "hosts": [] }), HashMap::new());
        assert_eq!((st, j["hosts"].as_str()), (200, Some("any")), "{raw}");
        let (st, j, _) = call(&v, BIND, &agent(&ws), json!({ "name": "RELAY", "hosts": ["a b"] }), HashMap::new());
        assert_eq!((st, j["error"]["code"].as_str()), (400, Some("bad_host")));
        let (st, j, _) = call(&v, BIND, &agent(&ws), json!({ "name": "RELAY" }), HashMap::new());
        assert_eq!((st, j["error"]["code"].as_str()), (400, Some("hosts_required")));
    });
}

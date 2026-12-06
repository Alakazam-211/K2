//! `vault.grant-compute` (0.46.20): an agent's `compute run --secret` on a
//! node no grant covers teaches the card; the card names the secret, its
//! description, the node and the env name, never the value; only the owner
//! allows it, at the desktop, with the vault confirm; Allow makes the CLI's
//! own grant through the grant route, audited with the card; a node off the
//! workspace's list, another workspace's node or secret, Deny and a stale
//! card change nothing. Test vault (fake key store), test DB, temp HOME; no
//! real agent is woken (turns go to `inject`'s sink).

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{ConfirmAction, Floor, Proof};
use k2_vault::{AuditQuery, Kind, Namespace, PutRequest, Scope, SecretBytes};
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, apply_as, ask, ask_ok, below_floor, card_of, id_of, last_turn, login, refused_code, row, seed, view, Ws};
use super::*;
use k2_core::brand::CLI_NAME;
use crate::vault::actor::{Channel, VaultCaller};

/// The fake value: never on a card, a turn or an audit line, nor its start.
const VALUE: &str = "zq7Xv9-k2test-compute-card-NOT-REAL-4471";
const DESC: &str = "Deploy key for the staging bucket";

fn uniq(prefix: &str) -> String {
    format!("{prefix}_{}", &uuid::Uuid::new_v4().simple().to_string()[..6].to_uppercase())
}

/// A secret in `ws`'s own vault, deliverable as env, with a description.
fn ws_secret(v: &k2_vault::LocalVault, ws: &Ws, name: &str, desc: &str) -> String {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(&ws.id), name, Kind::Generic);
    r.default_delivery = Some(Delivery::Env);
    r.delivery_ceiling = Some(Delivery::Env);
    r.description = desc.to_string();
    v.put(r, SecretBytes::from_slice(VALUE.as_bytes()), &Actor::Owner).expect("put").meta.id
}

/// An active node named `name`, granted to `ws` when given. Returns its id.
fn node(name: &str, ws: Option<&Ws>) -> String {
    let id = format!("node-vgc-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let labels = std::collections::BTreeMap::from([("os".to_string(), "linux".to_string())]);
    store::insert_pending_node(&conn, &id, name, &k2_core::compute::proto::crypto::sha256_hex(id.as_bytes()), "pem", &labels, "owner", "123456", 1).expect("node");
    store::confirm_node(&conn, &id, "owner", 2).expect("confirm");
    if let Some(ws) = ws {
        store::set_grant(&conn, &id, &ws.id, &store::GrantLimits::default(), "owner", 3).expect("grant");
    }
    id
}

fn set_list(ws: &Ws, nodes: Option<&[String]>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::compute::allow::set(&conn, &ws.id, nodes, "owner", 4).expect("allow list");
}

/// The grants of `secret` to `ws`'s jobs on `node_id`.
fn compute_grants(v: &k2_vault::LocalVault, ws: &Ws, node_id: &str, secret: &str) -> Vec<k2_vault::Grant> {
    v.grants_to(&Consumer::compute(&ws.id, node_id)).expect("grants").into_iter().map(|(g, _)| g).filter(|g| g.secret_id == secret).collect()
}

fn confirm_for(v: &k2_vault::LocalVault, request: &str, stamp: &str, method: &str) -> String {
    v.confirm.mint(SHARE_CONFIRM, Some(request), stamp, method)
}

/// The whole card document as text (every word any viewer could see).
fn card_text(ws: &Ws, card: &str) -> String {
    serde_json::to_string(&k2_core::overlay::get_thread_doc(&ws.conv, card).expect("doc read").expect("card doc")).expect("doc json")
}

fn audit_lines(card: &str) -> Vec<Value> {
    k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|e| e["event"] == AUDIT_EVENT && e["outcome"].as_str().is_some_and(|o| o.contains(&format!("card={card} "))))
        .collect()
}

/// A setup: workspace, a node granted to it and on its list, a secret.
struct Fix {
    v: std::sync::Arc<k2_vault::LocalVault>,
    ws: Ws,
    node: String,
    node_id: String,
    name: String,
    secret: String,
}

fn fix(tag: &str) -> Fix {
    let v = crate::vault::ensure_test_vault();
    let ws = seed(tag);
    let node_name = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let node_id = node(&node_name, Some(&ws));
    set_list(&ws, Some(std::slice::from_ref(&node_id)));
    let name = uniq("DEPLOY_KEY");
    let secret = ws_secret(&v, &ws, &name, DESC);
    Fix { v, ws, node: node_name, node_id, name, secret }
}

#[test]
fn the_card_is_the_owners_with_a_confirm_and_its_wall() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof), (Floor::Owner, Proof::SettingsConfirm { action: ConfirmAction::VaultShareService }));
    assert_eq!(r.spec.walls[0].matches, WallMatch::Code { status: 403, code: k2_core::compute::proto::secret::codes::NOT_GRANTED });
    let keys: Vec<&str> = r.spec.params.iter().map(|p| p.key).collect();
    assert_eq!(keys, ["secret", "node", "as", "envName"]);
    assert!(crate::routes::route_policy::lookup(ROUTE).and_then(|x| x.post).is_some(), "{ROUTE} has a POST row");
}

/// `compute run`'s refusal names the secret, the node and a non-default
/// env name; the walls map turns it into the exact Ask-with line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_refusal_names_what_to_ask_for_and_teaches_the_line() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgr");
    let n = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::node_by_id(&conn, &f.node_id).expect("node row")
    };
    let found = |env: Option<&str>| {
        let fd = crate::compute_secrets::find(&f.ws.id, &f.ws.handle, false, &[Ask { name: f.name.clone(), env: env.map(str::to_string) }]).expect("found");
        crate::compute_secrets::env_names(&f.ws.id, &n, &fd, &std::collections::BTreeMap::new()).expect("env names")
    };
    let resp = |envs: &[(Found, String, bool)]| -> Value {
        let r = crate::compute_secrets::not_granted(envs, &f.ws.handle, &n).expect("refused");
        serde_json::from_str(&crate::compute_routes::refusal_response(&r).body).expect("json")
    };
    let teach = |e: &Value| {
        let params = HashMap::new();
        let req = crate::permission::walls::Refused { status: 403, method: "POST", path: "/cli/compute/run", params: &params, body: None, response: e, workspace_id: "" };
        crate::permission::walls::permission_for(&req).expect("teaches")
    };
    let e = resp(&found(None));
    assert_eq!(e["error"]["code"], WALL_CODE, "{e}");
    assert_eq!((e["error"]["secret"].as_str(), e["error"]["node"].as_str()), (Some(f.name.as_str()), Some(f.node.as_str())), "{e}");
    assert!(e["error"].get("envName").is_none(), "the default env name is never named: {e}");
    assert!(!e.to_string().contains(&VALUE[..6]), "never the value");
    let p = teach(&e);
    assert_eq!(p["command"], format!("{CLI_NAME} permission request vault.grant-compute node={} secret={} --why \"<what you need it for>\"", f.node, f.name), "{p}");
    assert_eq!(p["approvers"], "owner", "{p}");
    let e = resp(&found(Some("STAGING_KEY")));
    assert_eq!(e["error"]["envName"], "STAGING_KEY", "{e}");
    let p = teach(&e);
    assert_eq!(
        p["command"],
        format!("{CLI_NAME} permission request vault.grant-compute envName=STAGING_KEY node={} secret={} --why \"<what you need it for>\"", f.node, f.name),
        "{p}"
    );
}

/// The card's words: the secret, its scope and description, the node and
/// the env name; never the value, its start or its length.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_card_shows_the_secret_its_description_and_the_node_never_the_value() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgw");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let vw = view(&f.ws, &card);
    let ws = &f.ws.handle;
    assert_eq!(vw["setting"], format!("Secret {} for {ws}'s compute jobs on {}", f.name, f.node), "{vw}");
    assert_eq!(
        vw["whatChanges"],
        format!("Let {ws}'s compute jobs on {} get the secret {} (ws:{ws}) as the environment variable {}.", f.node, f.name, f.name),
        "{vw}"
    );
    let cons = vw["consequences"].as_str().expect("consequences");
    assert!(cons.starts_with(&format!("What it's for: \"{DESC}\".")), "{cons}");
    assert!(cons.contains(&format!("Only {ws}'s own jobs, only on {}.", f.node)), "{cons}");
    assert_eq!(vw["proof"], json!({ "kind": "confirm", "action": SHARE_CONFIRM, "secretId": id }), "{vw}");
    assert_eq!(super::super::vault::confirm_reason(SHARE_CONFIRM, Some(&id)), Some(Ok(format!("send {} (ws:{ws}) to {ws}'s compute jobs on {} as {}", f.name, f.node, f.name))));
    let all = card_text(&f.ws, &card);
    for leak in [VALUE, &VALUE[..6], &VALUE[VALUE.len() - 6..]] {
        assert!(!all.contains(leak), "the card holds {leak:?}: {all}");
    }
    for w in ["characters", "bytes long", "length"] {
        assert!(!cons.contains(w), "nothing about the value's size: {cons}");
    }
    // The phone card is never offered for this card's confirm.
    assert!(crate::vault_routes::phone::desk_only(SHARE_CONFIRM, Some(&id)));
    assert!(!crate::vault_routes::phone::desk_only(SHARE_CONFIRM, Some("pr_other")));
    // A description that looks like a secret isn't shown.
    let g = fix("vgx");
    let odd = uniq("ODD_KEY");
    ws_secret(&g.v, &g.ws, &odd, "old token ghp_AbCdEfGhIjKlMnOp123456");
    let asked = ask_ok(&g.ws, ACTION, json!({ "secret": odd, "node": g.node }));
    let c = view(&g.ws, &card_of(&asked))["consequences"].as_str().unwrap_or_default().to_string();
    assert!(c.starts_with("Its description isn't shown here") && !c.contains("ghp_"), "{c}");
}

/// Only the owner, at the desktop, with the confirm: an Admin is below the
/// floor; no confirm, a confirm for another card, a phone's confirm or a
/// paired phone grant nothing and leave the card open. Then the owner's
/// Allow makes exactly the CLI's grant, audited with the card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_at_the_desktop_allows_it_and_it_is_the_clis_grant() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vga");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (id, card) = (id_of(&asked), card_of(&asked));
    let none = |what: &str| assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "{what}: nothing granted");

    let admin = login("vgadm", Role::Admin);
    below_floor(answer_as(&admin, &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, &format!("connect:{admin}"), "local-auth") })), "owner");
    // `apply` itself refuses an Admin too (the card stays for the owner).
    let who = Answerer::Login { user: admin.clone(), role: "admin".into() };
    assert_eq!(refused_code(apply_as(&id, &who, Some("x"))), super::super::chat_cards::OWNER_IN_PERSON);
    none("an admin");

    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{a}");
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, "pr_another", "owner", "local-auth") }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{a}");
    none("no confirm for this card");
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", crate::vault_routes::phone::METHOD) }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!(crate::agent_access::DESKTOP_ONLY)), "a phone's confirm: {a}");
    assert!(row(&id).is_answerable(), "the card stays open for the desktop");
    none("a phone's confirm");
    // A paired phone answering (an Owner login): refused before any confirm.
    let owner_login = login("vgown", Role::Owner);
    let phone = crate::agent_access::Phone { username: owner_login.clone(), session_id: "s".into(), device_id: "d".into() };
    let who = Answerer::Login { user: owner_login.clone(), role: "owner".into() };
    let r = crate::agent_access::presence::with_answer_phone(Some(phone), || apply_as(&id, &who, Some("x")));
    assert_eq!(refused_code(r), crate::agent_access::DESKTOP_ONLY);
    none("a paired phone");

    // The owner at the desktop.
    let (s, a) = answer_as("owner", &f.ws, &card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, &id, "owner", "local-auth") }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_eq!(row(&id).state.as_str(), "approved");
    let made = compute_grants(&f.v, &f.ws, &f.node_id, &f.secret);
    assert_eq!(made.len(), 1, "{made:?}");
    let g = &made[0];

    // The CLI's own grant, for the same secret on a second node, as the
    // owner token from the owner's terminal (`k2 vault grant NAME --scope
    // ws:<ws> --to compute:<ws>/<node> --as env --env-name NAME`).
    let node2 = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let node2_id = node(&node2, Some(&f.ws));
    let tok = f.v.confirm.mint(crate::vault_routes::GRANT_READ_CONFIRM_ACTION, Some(&f.secret), "owner", "local-auth");
    let body = json!({
        "scope": "workspace", "workspace": f.ws.handle, "name": f.name,
        "to": format!("compute:{}/{node2}", f.ws.handle), "as": "env", "envName": f.name, "confirmToken": tok,
    });
    let owner = VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None };
    let r = crate::vault_routes::handle_on(&f.v, ROUTE, Ok(owner), body.to_string().as_bytes(), &HashMap::new(), "test", None);
    assert!(r.status.starts_with("200"), "{}", r.body);
    let by_cli = compute_grants(&f.v, &f.ws, &node2_id, &f.secret);
    assert_eq!(by_cli.len(), 1, "{by_cli:?}");
    let c = &by_cli[0];
    assert_eq!(
        (g.consumer.kind, &g.version_selector, g.delivery, &g.env_name, &g.file_name, &g.hosts_narrowed, &g.granted_by, &g.expires_at),
        (c.consumer.kind, &c.version_selector, c.delivery, &c.env_name, &c.file_name, &c.hosts_narrowed, &c.granted_by, &c.expires_at),
        "the card's grant is the CLI's"
    );
    assert_eq!(g.consumer, Consumer::compute(&f.ws.id, &f.node_id), "only the asking workspace's jobs, only on that node");

    // Audited: the vault's own grant row, as for the CLI's, plus the card's line.
    let rows = f.v.audit(&AuditQuery { secret_id: Some(f.secret.clone()), ..Default::default() }, &Actor::Owner).expect("vault audit");
    let grants: Vec<&k2_vault::AuditRow> = rows.iter().filter(|r| r.action == "grant" && r.outcome == "ok").collect();
    assert_eq!(grants.len(), 2, "one vault grant row each (card, CLI): {rows:?}");
    assert!(grants.iter().all(|r| r.actor == grants[0].actor), "the same actor on both: {grants:?}");
    let lines = audit_lines(&id);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["user"], "owner", "{lines:?}");
    assert_eq!(
        lines[0]["outcome"],
        format!("ok {} (ws:{}) to compute:{}/{} as env envName={} card={id} via=permission-card", f.name, f.ws.handle, f.ws.handle, f.node, f.name),
        "{lines:?}"
    );
    let turn = last_turn(&f.ws);
    assert!(turn.contains("approved by owner") && turn.contains("run your job again"), "{turn}");
    assert!(!turn.contains("once,"), "a grant that stays never reads as once: {turn}");
    assert!(!turn.contains(&VALUE[..6]) && !lines[0].to_string().contains(&VALUE[..6]), "never the value");
    // Asked again: already done, no card.
    let (s, v) = ask(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    assert_eq!((s.as_str(), v["status"].as_str()), ("200 OK", Some("already_done")), "{v}");
}

/// No card for a node it may not use, another workspace's node or secret,
/// or a workspace in `node=`; the refusal says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nodes_and_secrets_it_may_not_use_are_refused_with_no_card() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let f = fix("vgn");
    let refused = |params: Value| -> String {
        let (s, v) = ask(&f.ws, ACTION, params);
        assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
        assert!(v.get("card").is_none(), "{v}");
        v["error"]["hint"].as_str().expect("hint").to_string()
    };
    // Granted to it but off its node list.
    let off_name = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let off_id = node(&off_name, Some(&f.ws));
    let h = refused(json!({ "secret": f.name, "node": off_name }));
    assert!(h.contains("is not on workspace") && h.contains(&format!("compute.allow-nodes nodes={off_name}")), "{h}");
    // On no list but not granted to it (another workspace's node).
    let other = seed("vgo");
    let theirs = format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    node(&theirs, Some(&other));
    let h = refused(json!({ "secret": f.name, "node": theirs }));
    assert!(h.contains("isn't granted to workspace"), "{h}");
    // A workspace (or a lane, or every node) in node=.
    for bad in [format!("{}/{}", other.handle, f.node), format!("{}/*", f.ws.handle), "*".to_string(), format!("lane:x/{}", f.node)] {
        let h = refused(json!({ "secret": f.name, "node": bad }));
        assert!(h.contains("own compute jobs, on one node"), "{bad}: {h}");
    }
    // Another workspace's secret reads like a missing one.
    let theirs_secret = uniq("THEIR_KEY");
    ws_secret(&f.v, &other, &theirs_secret, "x");
    let a = refused(json!({ "secret": format!("k2v://ws/{}/{theirs_secret}", other.handle), "node": f.node }));
    let b = refused(json!({ "secret": format!("k2v://ws/{}/NO_SUCH_KEY", other.handle), "node": f.node }));
    assert_eq!(a.replace(&theirs_secret, "X"), b.replace("NO_SUCH_KEY", "X"), "the same words whether or not it exists");
    assert!(compute_grants(&f.v, &f.ws, &off_id, &f.secret).is_empty());
}

/// Deny, and every stale click, change nothing and say why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deny_and_stale_cards_change_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let allow = |f: &Fix, id: &str, card: &str| answer_as("owner", &f.ws, card, json!({ "answer": "Allow", "confirmToken": confirm_for(&f.v, id, "owner", "local-auth") }));

    // Deny.
    let f = fix("vgd");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let (s, a) = answer_as("owner", &f.ws, &card_of(&asked), json!({ "answer": "Deny", "reason": "use the read-only key" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&asked)).state.as_str(), "denied");
    assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "deny grants nothing");
    assert!(audit_lines(&id_of(&asked)).is_empty());

    // The node left the list.
    let f = fix("vgl");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    let other = node(&format!("rig-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]), Some(&f.ws));
    set_list(&f.ws, Some(std::slice::from_ref(&other)));
    let (s, a) = allow(&f, &id_of(&asked), &card_of(&asked));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&asked));
    assert_eq!(r.state.as_str(), "stale", "{a}");
    assert!(r.result_message.as_deref().unwrap_or_default().contains("is not on workspace"), "{:?}", r.result_message);
    assert!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).is_empty(), "nothing granted");

    // The secret was deleted.
    let f = fix("vgs");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    f.v.destroy(&Selector::Id(f.secret.clone()), &Actor::Owner).expect("destroy");
    let (s, a) = allow(&f, &id_of(&asked), &card_of(&asked));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&asked));
    assert_eq!(r.state.as_str(), "stale", "{a}");
    assert!(r.result_message.as_deref().unwrap_or_default().contains("is disabled or destroyed"), "{:?}", r.result_message);
    assert!(audit_lines(&id_of(&asked)).is_empty());

    // A grant is already there (a person ran the command meanwhile).
    let f = fix("vgg");
    let asked = ask_ok(&f.ws, ACTION, json!({ "secret": f.name, "node": f.node }));
    f.v.grant(
        k2_vault::GrantRequest {
            selector: Selector::Id(f.secret.clone()),
            consumer: Consumer::compute(&f.ws.id, &f.node_id),
            delivery: Delivery::Env,
            env_name: None,
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        },
        &Actor::Owner,
    )
    .expect("the owner's grant");
    let (s, a) = allow(&f, &id_of(&asked), &card_of(&asked));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&asked)).state.as_str(), "already_done", "{a}");
    assert_eq!(compute_grants(&f.v, &f.ws, &f.node_id, &f.secret).len(), 1, "no second grant");
    assert!(audit_lines(&id_of(&asked)).is_empty());
}

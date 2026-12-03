//! Route-level tests for `/cli/vault/*` (V2 must-haves, §19a + §23.7).
//! Temp vault + fake key store; never the real home or keychain.

use std::collections::HashMap;
use std::sync::Arc;

use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::{Actor, AgentActor, KeyStore, LocalVault, OpenOptions, Role};
use serde_json::{json, Value};

// Also brings the parent's `base64::Engine as _` (encode/decode below); a
// second import of it here is unused to rustc 1.99 (Linux gate).
use super::*;
use crate::vault::actor::{Channel, VaultCaller};

const SENTINEL: &str = "k2test_ROUTE_SENTINEL_5e4d3c2b1a0918273645";

struct T {
    _dir: TestDir,
    v: Arc<LocalVault>,
}

fn vault() -> T {
    let dir = TestDir::new("routes");
    let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
    let v = Arc::new(LocalVault::open(dir.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open"));
    T { _dir: dir, v }
}

fn owner() -> VaultCaller {
    VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None }
}

fn owner_tty() -> VaultCaller {
    VaultCaller { actor: Actor::Owner, channel: Channel::Tty, session_id: None }
}

fn login(role: Role) -> VaultCaller {
    VaultCaller { actor: Actor::Login { username: "lee".into(), role }, channel: Channel::Login, session_id: None }
}

fn agent(ws: &str, manage: bool) -> VaultCaller {
    VaultCaller {
        actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("sess-9".into()), shell: false, vault_manage: manage }),
        channel: Channel::Plain,
        session_id: Some("sess-9".into()),
    }
}

fn shell(ws: &str) -> VaultCaller {
    VaultCaller {
        actor: Actor::Agent(AgentActor { workspace_id: ws.into(), session_id: Some("sess-s".into()), shell: true, vault_manage: false }),
        channel: Channel::Plain,
        session_id: Some("sess-s".into()),
    }
}

fn call(t: &T, path: &str, c: &VaultCaller, body: Value) -> (u16, Value) {
    call_p(t, path, c, body, HashMap::new())
}

fn call_p(t: &T, path: &str, c: &VaultCaller, body: Value, params: HashMap<String, String>) -> (u16, Value) {
    let b = if body.is_null() { vec![] } else { body.to_string().into_bytes() };
    let r = handle_on(&t.v, path, Ok(c.clone()), &b, &params, "test", None);
    let code: u16 = r.status[..3].parse().expect("status");
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json body for {path}: {}", r.body));
    (code, v)
}

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s.as_bytes())
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

fn set_server(t: &T, name: &str, value: &str) {
    let (s, v) = call(t, SET, &owner(), json!({ "name": name, "scope": "server", "hosts": ["api.stripe.com"], "valueB64": b64(value) }));
    assert_eq!(s, 200, "{v}");
}

/// This computer's own user check, faked for this test's thread only:
/// `method` is what it offers the owner (`None`: nothing), `approve` the
/// person's answer to a prompt. Cleared on drop.
struct Presence;

impl Presence {
    fn offers(method: Option<&'static str>, approve: bool) -> Self {
        presence::fake::set(Some(presence::fake::Fake { method, approve }));
        Presence
    }

    /// The Mac's sheet, approved.
    fn approving() -> Self {
        Self::offers(Some(presence::LOCAL_AUTH), true)
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        presence::fake::set(None);
    }
}

/// A token from this computer's own user check for one first-setup step.
fn presence_token(t: &T, c: &VaultCaller, action: &str, secret: Option<&str>) -> String {
    let mut body = json!({ "action": action, "method": presence::LOCAL_AUTH });
    if let Some(sid) = secret {
        body["secretId"] = json!(sid);
    }
    let (s, v) = call(t, CONFIRM_FINISH, c, body);
    assert_eq!(s, 200, "{action}: {v}");
    v["token"].as_str().expect("token").to_string()
}

/// A vault password, set straight on the vault (the setup route's own
/// tests are below: the Owner's own password in the same form).
fn set_vault_password(t: &T, pw: &str) {
    t.v.set_confirm_password(pw, &Actor::Owner).expect("vault password");
}

/// This computer's own check for the owner token's confirms (Touch ID or
/// the Mac's password), faked as approved on every OS. The fake it found
/// is put back on drop.
struct LocalAuth(Option<test_hooks::LaFake>);

impl LocalAuth {
    fn approving() -> Self {
        let was = test_hooks::local_auth_fake();
        test_hooks::set_local_auth_fake(Some(|_r| Ok(())));
        LocalAuth(was)
    }
}

impl Drop for LocalAuth {
    fn drop(&mut self) {
        test_hooks::set_local_auth_fake(self.0);
    }
}

/// `c`'s own confirm for `action` (0.47.0; never the vault password): the
/// owner token through this computer's check (faked), a login's own
/// sign-in password (minted as the connect-password check would).
fn own_confirm(t: &T, c: &VaultCaller, action: &str, secret: Option<&str>) -> String {
    if matches!(c.actor, Actor::Owner) && c.channel != Channel::Login {
        let _la = LocalAuth::approving();
        let mut body = json!({ "action": action, "method": "local-auth" });
        if let Some(sid) = secret {
            body["secretId"] = json!(sid);
        }
        let (s, v) = call(t, CONFIRM_FINISH, c, body);
        assert_eq!(s, 200, "{action} for {:?}: {v}", c.actor);
        v["token"].as_str().expect("token").to_string()
    } else {
        t.v.confirm.mint(action, secret, &c.actor.stamp(), presence::CONNECT_PASSWORD)
    }
}

/// A `carry-export` confirm for `c` on `t`, bound to the target vault id:
/// the person's own confirm.
fn carry_token(t: &T, c: &VaultCaller, target: &str) -> String {
    own_confirm(t, c, crate::vault_use_routes::CARRY_EXPORT_CONFIRM, Some(target))
}

/// `body` (a carry export's) with `c`'s confirm for its target vault.
fn confirmed(t: &T, c: &VaultCaller, mut body: Value) -> Value {
    let target = body["targetVaultId"].as_str().expect("targetVaultId").to_string();
    body["confirmToken"] = json!(carry_token(t, c, &target));
    body
}

/// A recovery key, shown and confirmed by a person at this computer.
/// Returns the phrase.
fn set_up_recovery(t: &T) -> String {
    let _p = Presence::approving();
    let tok = presence_token(t, &owner_tty(), presence::RECOVERY_SETUP, None);
    let (s, v) = call(t, RECOVERY_SHOW_ONCE, &owner_tty(), json!({ "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    let phrase = v["phrase"].as_str().expect("phrase").to_string();
    let words: Vec<&str> = phrase.split(' ').collect();
    let (s, v2) = call(t, RECOVERY_CONFIRM, &owner_tty(), json!({ "id": v["id"], "words": [words[2], words[10], words[19]] }));
    assert_eq!(s, 200, "{v2}");
    assert_eq!(t.v.status().recovery, "confirmed");
    phrase
}

#[test]
fn sentinel_never_leaves_through_management_routes() {
    let t = vault();
    let a = agent("ws1", false);
    let (s, v) = call(&t, SET, &a, json!({ "name": "STRIPE_KEY", "kind": "api_key", "hosts": ["api.stripe.com"], "valueB64": b64(SENTINEL) }));
    assert_eq!(s, 200, "{v}");
    let mut seen = vec![v.to_string()];
    let sel = json!({ "name": "STRIPE_KEY" });
    for (path, body) in [
        (POLICY, json!({ "name": "STRIPE_KEY", "description": "narrowed" })),
        (ROTATE, json!({ "name": "STRIPE_KEY", "valueB64": b64(&format!("{SENTINEL}-2")) })),
        (DISABLE, sel.clone()),
    ] {
        let (_, v) = call(&t, path, &a, body);
        seen.push(v.to_string());
    }
    let mut p = HashMap::new();
    p.insert("name".to_string(), "STRIPE_KEY".to_string());
    for path in [LIST, SHOW, STATUS, DOCTOR, REQUESTS, AUDIT] {
        let (_, v) = call_p(&t, path, &a, Value::Null, p.clone());
        seen.push(v.to_string());
        let (_, v) = call_p(&t, path, &owner(), Value::Null, p.clone());
        seen.push(v.to_string());
    }
    for s in &seen {
        assert!(!s.contains(SENTINEL), "a response leaked the value: {s}");
        assert!(!s.contains(&b64(SENTINEL)), "a response leaked the value (base64): {s}");
    }
    // Nor the audit log.
    let rows = t.v.audit(&Default::default(), &Actor::Owner).expect("audit");
    assert!(!serde_json::to_string(&rows).expect("json").contains(SENTINEL));
}

#[test]
fn values_on_the_url_are_refused() {
    let t = vault();
    let mut p = HashMap::new();
    p.insert("value".to_string(), "x".to_string());
    let (s, v) = call_p(&t, SET, &owner(), json!({ "name": "A", "valueB64": b64("abcdefgh") }), p);
    assert_eq!(s, 400);
    assert_eq!(code(&v), "value_on_argv");
}

#[test]
fn passports_are_refused_on_every_person_route() {
    let t = vault();
    for c in [agent("ws1", true), shell("ws1")] {
        for path in PASSPORT_DENIED {
            let (s, v) = call(&t, path, &c, json!({}));
            assert_eq!(s, 403, "{path} must refuse passports: {v}");
            assert_eq!(code(&v), "owner_only", "{path}");
        }
    }
    // And the agent-verb gate itself never lets them through.
    for path in PASSPORT_DENIED {
        assert!(!crate::session_token::is_agent_verb(path), "{path} must not be an agent verb");
    }
    for path in [STATUS, LIST, SHOW, SET, ROTATE, POLICY, GRANT, REVOKE, DISABLE, ENABLE, DESTROY, GET, AUDIT, REQUESTS, DOCTOR] {
        assert!(crate::session_token::is_agent_verb(path), "{path} should be an agent verb");
    }
}

/// The vault routes an agent's passport is designed to use (prd-k2-vault-v1
/// KV14, prd-vault-for-agents-v1, prd-vault-gaps-v1, the handoff PRD). Each
/// handler decides what the agent may do there; the agent-verb gate in front
/// of the cell socket and TCP must let the passport reach it. `k2 vault run`
/// missed the gate from 0.46.11 to 0.46.20 (`owner_only`, "It can't be
/// requested."): its route tests called the handler directly.
const AGENT_VAULT_ROUTES: &[&str] = &[
    STATUS,
    LIST,
    SHOW,
    PRESETS,
    PUBLIC_KEY,
    AGENT_POLICY,
    SET,
    ROTATE,
    POLICY,
    GRANT,
    REVOKE,
    DISABLE,
    ENABLE,
    DESTROY,
    GET,
    AUDIT,
    REQUESTS,
    DOCTOR,
    "/cli/vault/fetch",
    "/cli/vault/env-file",
    "/cli/vault/file",
    "/cli/vault/proxy-url",
    "/cli/vault/sync",
    "/cli/vault/import",
    "/cli/vault/service",
    "/cli/vault/run",
    "/cli/vault/run-helper",
    "/cli/vault/placements",
    "/cli/vault/placement/add",
    "/cli/vault/placement/done",
    "/cli/vault/placement/remove",
    "/cli/vault/recipient",
    "/cli/vault/carry/import",
    "/cli/vault/send",
    "/cli/vault/incoming",
    "/cli/vault/sent",
    "/cli/vault/accept-from",
    "/cli/vault/ask",
    "/cli/vault/asks",
    "/cli/vault/unsend",
    "/cli/vault/send-allow",
    // vault-ssh-passport: an agent's own ssh keys (public halves only) and
    // the managed ssh config's state. Its set reaches the handler, which
    // refuses a passport (a person's choice): the agent's card.
    crate::vault_sshkey_routes::NEW,
    crate::vault_sshkey_routes::IMPORT,
    crate::vault_sshkey_routes::LIST,
    crate::vault_sshkey_routes::PUBLIC,
    crate::vault_sshkey_routes::BIND,
    crate::vault_sshkey_routes::CONFIG,
    crate::vault_sshkey_routes::CONFIG_SET,
];

/// A person's vault routes: [`PASSPORT_DENIED`], plus the two whose handlers
/// refuse every passport (carry export, deciding an incoming secret).
fn owner_only_vault_routes() -> Vec<&'static str> {
    let mut v = PASSPORT_DENIED.to_vec();
    v.extend(["/cli/vault/carry/export", "/cli/vault/incoming/decide", "/cli/vault/legacy-export"]);
    v
}

#[test]
fn every_vault_route_meant_for_agents_passes_the_agent_verb_gate() {
    let missing: Vec<&str> = AGENT_VAULT_ROUTES.iter().copied().filter(|p| !crate::session_token::is_agent_verb(p)).collect();
    assert!(missing.is_empty(), "agent vault routes an agent's passport can't reach (owner_only at the gate): {missing:?}");
    for p in AGENT_VAULT_ROUTES {
        assert!(is_route(p), "{p} is not a vault route");
    }
}

#[test]
fn owner_only_vault_routes_are_on_neither_list() {
    let owner_only = owner_only_vault_routes();
    for p in &owner_only {
        assert!(!crate::session_token::is_agent_verb(p), "{p} must not be an agent verb");
        // The allowlist on its own: the denylist must never be the only
        // thing keeping a person's route from an agent.
        assert!(!crate::session_token::on_agent_allow_list(p), "{p} is named on the agent allowlist");
    }
    // Every vault route is placed: meant for agents, or a person's. A new
    // one that is neither fails here before it ships unreachable.
    let unplaced: Vec<&str> = crate::routes::route_policy::ROUTES
        .iter()
        .map(|r| r.path)
        .filter(|p| p.starts_with("/cli/vault/") && !AGENT_VAULT_ROUTES.contains(p) && !owner_only.contains(p))
        .collect();
    assert!(unplaced.is_empty(), "vault routes neither meant for agents nor a person's: {unplaced:?}");
}

#[test]
fn reveal_needs_a_single_use_confirm_bound_to_the_secret() {
    // Its own home: "no owner login" must mean this test's empty login
    // store, never another test's Owner logins made in the same process
    // (cargo test runs them side by side).
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    set_server(&t, "A", SENTINEL);
    set_server(&t, "B", "other-value-123");
    let (s, v) = call(&t, REVEAL, &owner(), json!({ "name": "A", "scope": "server" }));
    assert_eq!(s, 403, "{v}");
    assert_eq!(code(&v), "vault_confirm_required");
    // No owner login and no Touch ID: no way to confirm (a Mac has one).
    let (s, v) = call(&t, CONFIRM_START, &owner(), json!({ "action": "reveal" }));
    if cfg!(target_os = "macos") {
        assert_eq!(s, 200, "{v}");
    } else {
        assert_eq!(code(&v), "no_confirm_method");
    }
    // 0.47.0: a vault password never confirms anything.
    set_vault_password(&t, "correct horse battery");
    let a_id = t.v.meta(&k2_vault::Selector::user(k2_vault::Scope::server(), "A"), &Actor::Owner).expect("meta").id;
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "reveal", "secretId": a_id, "method": "vault-password", "password": "correct horse battery" }));
    assert_eq!((s, code(&v)), (400, "bad_method"), "{v}");
    // This computer's check, declined: nothing minted.
    test_hooks::set_local_auth_fake(Some(|_r| Err(VaultError::new("confirm_failed", 403, "declined"))));
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "reveal", "secretId": a_id, "method": "local-auth" }));
    test_hooks::set_local_auth_fake(None);
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    assert!(v.get("token").is_none(), "{v}");
    let _la = LocalAuth::approving();
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "reveal", "secretId": a_id, "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let tok = v["token"].as_str().expect("token").to_string();
    // Bound to A: B is refused (and the token burns).
    let (s, _) = call(&t, REVEAL, &owner(), json!({ "name": "B", "scope": "server", "confirmToken": tok }));
    assert_eq!(s, 403);
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "reveal", "secretId": a_id, "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let tok = v["token"].as_str().expect("token").to_string();
    let (s, v) = call(&t, REVEAL, &owner(), json!({ "name": "A", "scope": "server", "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    let got = base64::engine::general_purpose::STANDARD.decode(v["valueB64"].as_str().expect("b64")).expect("decode");
    assert_eq!(got, SENTINEL.as_bytes());
    let (s, _) = call(&t, REVEAL, &owner(), json!({ "name": "A", "scope": "server", "confirmToken": tok }));
    assert_eq!(s, 403, "single use");
}

#[test]
fn recovery_is_for_people_even_on_a_fresh_vault() {
    let t = vault();
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({}));
    assert_eq!(s, 403, "{v}");
    assert_eq!(code(&v), "person_required");
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &agent("ws1", true), json!({}));
    assert_eq!(s, 403, "{v}");
    let r = handle_on(&t.v, RECOVERY_SHOW_ONCE, Ok(owner()), b"{}", &HashMap::new(), "vault.sock", Some("runs inside K2 (a K2 terminal or agent)"));
    assert!(r.status.starts_with("403"), "{}", r.body);
    assert!(r.body.contains("runs inside K2"));
    // A person over the vault socket, with this computer's own user check.
    set_up_recovery(&t);
    // A second show-once doesn't silently replace it.
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner_tty(), json!({}));
    assert_eq!(s, 409, "{v}");
    // A Connect owner login is a person too.
    let (s, v) = call(&t, RECOVERY_ROTATE, &login(Role::Owner), json!({}));
    assert_eq!(s, 403, "rotate needs a confirm: {v}");
}

/// 0.45.4 blocker: Settings → Vault (the K2 app, owner token over TCP)
/// couldn't set up the recovery key at all. This computer's own user check
/// stands in for the person channel.
#[test]
fn the_app_sets_up_the_recovery_key_after_a_confirm() {
    let t = vault();
    // Without a confirm the app is still refused (VS2), and says where to go.
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({}));
    assert_eq!(s, 403, "{v}");
    assert_eq!(code(&v), "person_required");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("Settings → Vault"), "{v}");
    let _p = Presence::approving();
    let _la = LocalAuth::approving();
    // A confirm for another action doesn't count.
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "rekey", "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let wrong = v["token"].as_str().expect("token").to_string();
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({ "confirmToken": wrong }));
    assert_presence_required(s, &v, "a confirm for another action");
    // The app's confirm for recovery setup: this computer's own check.
    let tok = presence_token(&t, &owner(), presence::RECOVERY_SETUP, None);
    // Agents never get here, token or not.
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &agent("ws1", true), json!({ "confirmToken": tok }));
    assert_eq!(s, 403, "{v}");
    assert_eq!(code(&v), "owner_only");
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({ "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    let phrase = v["phrase"].as_str().expect("phrase").to_string();
    let words: Vec<&str> = phrase.split(' ').collect();
    assert_eq!(words.len(), 24);
    assert_eq!(v["checkWords"], json!([3, 11, 20]));
    // Single use: the same token can't show a second phrase.
    let (s, _) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({ "confirmToken": tok }));
    assert_eq!(s, 403, "single use");
    // Wrong words: refused, still unconfirmed.
    let (s, v2) = call(&t, RECOVERY_CONFIRM, &owner(), json!({ "id": v["id"], "words": ["a", "b", "c"] }));
    assert_eq!(s, 400, "{v2}");
    assert_eq!(t.v.status().recovery, "unconfirmed");
    // Start again and type the right words back, from the app.
    let tok = presence_token(&t, &owner(), presence::RECOVERY_SETUP, None);
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({ "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    let phrase = v["phrase"].as_str().expect("phrase").to_string();
    let words: Vec<&str> = phrase.split(' ').collect();
    let (s, v) = call(&t, RECOVERY_CONFIRM, &owner(), json!({ "id": v["id"], "words": [words[2], words[10], words[19]] }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["recovery"], "confirmed");
    assert_eq!(t.v.status().recovery, "confirmed");
    // Once confirmed, show-once doesn't replace it; rotate needs its own confirm.
    let tok = presence_token(&t, &owner(), presence::RECOVERY_SETUP, None);
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner(), json!({ "confirmToken": tok }));
    assert_eq!(s, 409, "{v}");
    assert_eq!(code(&v), "recovery_exists");
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "recovery-rotate", "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, RECOVERY_ROTATE, &owner(), json!({ "confirmToken": v["token"] }));
    assert_eq!(s, 200, "rotate from the app after a confirm: {v}");
}

#[test]
fn an_agent_with_the_owner_token_cannot_finish_someone_elses_recovery_without_the_words() {
    let t = vault();
    // A person starts on the vault socket; the raw owner token can't
    // confirm without the words only that person saw.
    let _p = Presence::approving();
    let tok = presence_token(&t, &owner_tty(), presence::RECOVERY_SETUP, None);
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner_tty(), json!({ "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    let (s, v2) = call(&t, RECOVERY_CONFIRM, &owner(), json!({ "id": v["id"], "words": ["abandon", "abandon", "abandon"] }));
    assert_eq!(s, 400, "{v2}");
    assert_eq!(t.v.status().recovery, "unconfirmed");
    // An unknown id is refused.
    let (s, v2) = call(&t, RECOVERY_CONFIRM, &owner(), json!({ "id": "nope", "words": ["a", "b", "c"] }));
    assert_eq!(s, 409, "{v2}");
    // Passports never reach confirm.
    let (s, v2) = call(&t, RECOVERY_CONFIRM, &agent("ws1", true), json!({ "id": v["id"], "words": ["a", "b", "c"] }));
    assert_eq!(s, 403, "{v2}");
}

#[test]
fn it_agents_share_server_secrets_with_others_only() {
    // `session:<id>` is looked up in ~/.k2/hook-sessions.json.
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    set_server(&t, "OPENAI", "k2test-0123456789abcdef");
    let it = agent("it-ws", true);
    // Workspace names resolve through the DB; use the id form the
    // handler accepts for an agent's own and another workspace.
    let g = |to: &str| json!({ "name": "OPENAI", "scope": "server", "to": to });
    let (s, v) = call(&t, GRANT, &it, g("session:sess-9"));
    assert_eq!(s, 403, "own session: {v}");
    assert_eq!(code(&v), "vault_self_grant");
    let (s, v) = call(&t, GRANT, &it, g("ws:*"));
    assert_eq!(s, 403, "{v}");
    // A plain agent can't even see the server secret.
    let (s, v) = call(&t, GRANT, &agent("plain", false), g("ws:*"));
    assert_eq!(s, 404, "{v}");
}

#[test]
fn agents_cannot_widen_person_given_secrets_over_the_routes() {
    let t = vault();
    let (s, v) = call(&t, SET, &owner(), json!({ "name": "STRIPE", "scope": "server", "hosts": ["api.stripe.com"], "valueB64": b64(SENTINEL) }));
    assert_eq!(s, 200, "{v}");
    let it = agent("it", true);
    let (s, v) = call(&t, POLICY, &it, json!({ "name": "STRIPE", "scope": "server", "addHosts": ["evil.example"] }));
    assert_eq!(s, 403, "{v}");
    assert_eq!(code(&v), "vault_owner_confirm_required");
    let (s, v) = call(&t, POLICY, &it, json!({ "name": "STRIPE", "scope": "server", "addHosts": ["*.stripe.com"] }));
    assert_eq!(s, 400, "{v}");
    assert_eq!(code(&v), "wildcard_not_allowed");
    // The owner token keeps owner rights in 0.45.2 (VS1 deferred): audited.
    let (s, v) = call(&t, POLICY, &owner(), json!({ "name": "STRIPE", "scope": "server", "addHosts": ["files.stripe.com"] }));
    assert_eq!(s, 200, "{v}");
    // A Member can't widen.
    let (s, v) = call(&t, POLICY, &login(Role::Member), json!({ "name": "STRIPE", "scope": "server", "addHosts": ["x.stripe.com"] }));
    assert_eq!(s, 403, "{v}");
}

#[test]
fn get_is_for_agents_with_an_api_grant_only() {
    let t = vault();
    let a = agent("ws1", false);
    let (s, v) = call(&t, SET, &a, json!({ "name": "TOKEN", "hosts": ["api.example.com"], "valueB64": b64("agent-made-token-123") }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, GET, &a, json!({ "name": "TOKEN" }));
    assert_eq!(s, 403, "fetch-only: {v}");
    // Its own secret: it may raise delivery to api, then read it.
    let (s, v) = call(&t, POLICY, &a, json!({ "name": "TOKEN", "ceiling": "api", "delivery": "api" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, GET, &a, json!({ "name": "TOKEN" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, GET, &owner(), json!({ "name": "TOKEN", "scope": "server" }));
    assert_eq!(s, 403, "people use reveal: {v}");
    assert_eq!(code(&v), "use_reveal");
}

#[test]
fn key_operations_need_the_owner_and_a_confirm() {
    let t = vault();
    let (s, v) = call(&t, REKEY, &owner(), json!({}));
    assert_eq!(s, 403, "{v}");
    let (s, v) = call(&t, KEK_ROTATE, &login(Role::Admin), json!({}));
    assert_eq!(s, 403, "{v}");
    assert_eq!(code(&v), "owner_only");
}

#[test]
fn status_tells_people_how_to_confirm_recovery_and_is_honest() {
    let t = vault();
    let (s, v) = call(&t, STATUS, &agent("ws1", false), Value::Null);
    assert_eq!(s, 200);
    assert_eq!(v["recovery"], "unconfirmed");
    assert!(v["recoveryHint"].as_str().expect("hint").contains("Agents: don't run it"));
    assert_eq!(v["keyHome"], "fake");
    assert!(v["honest"].as_str().expect("honest").contains("never shown to guests"));
}

#[test]
fn local_auth_confirm_uses_the_fake_in_tests() {
    let t = vault();
    test_hooks::set_local_auth_fake(Some(|_r| Ok(())));
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "rekey", "method": "local-auth" }));
    test_hooks::set_local_auth_fake(None);
    assert_eq!(s, 200, "{v}");
    let tok = v["token"].as_str().expect("token");
    let (s, v) = call(&t, REKEY, &owner(), json!({ "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
}

/// Touch ID is offered only to the owner at the server's Mac: a login,
/// whoever holds its session, can't make the Mac ask (the method it didn't
/// get is refused, and the check never runs).
#[test]
fn a_login_never_makes_the_mac_ask() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let t = vault();
    test_hooks::set_local_auth_fake(Some(|_r| {
        ASKED.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let mut refused = Vec::new();
    for role in [Role::Owner, Role::Admin] {
        let (s, v) = call(&t, CONFIRM_FINISH, &login(role), json!({ "action": "rekey", "method": "local-auth" }));
        refused.push((s, code(&v).to_string()));
    }
    let asked = ASKED.load(Ordering::SeqCst);
    test_hooks::set_local_auth_fake(None);
    assert_eq!(refused, vec![(400, "bad_method".to_string()), (400, "bad_method".to_string())]);
    assert_eq!(asked, 0, "the Mac was never asked");
}

#[test]
fn moving_secrets_needs_an_admin_or_an_agent_allowed_to_manage() {
    let t = vault();
    use crate::vault_use_routes::RECIPIENT;
    let (s, v) = call(&t, RECIPIENT, &agent("ws1", false), Value::Null);
    assert_eq!(s, 403, "{v}");
    let (s, v) = call(&t, RECIPIENT, &shell("ws1"), Value::Null);
    assert_eq!(s, 403, "{v}");
    let (s, v) = call(&t, RECIPIENT, &login(Role::Member), Value::Null);
    assert_eq!(s, 403, "{v}");
    let (s, v) = call(&t, RECIPIENT, &agent("ws1", true), Value::Null);
    assert_eq!(s, 200, "{v}");
    assert!(v["recipient"].as_str().expect("recipient").starts_with("age1"));
    let (s, v) = call(&t, RECIPIENT, &login(Role::Admin), Value::Null);
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["vaultId"].as_str().expect("vaultId"), t.v.vault_id());
}

#[test]
fn a_carry_opens_only_in_the_target_vault_and_lists_before_applying() {
    use crate::vault_use_routes::{CARRY_EXPORT, CARRY_IMPORT, RECIPIENT};
    let src = vault();
    let dst = vault();
    let other = vault();
    set_server(&src, "STRIPE_KEY", SENTINEL);
    let (s, r) = call(&dst, RECIPIENT, &owner(), Value::Null);
    assert_eq!(s, 200, "{r}");
    let body = json!({ "targetRecipient": r["recipient"], "targetVaultId": r["vaultId"], "server": ["STRIPE_KEY"] });
    let (s, ex) = call(&src, CARRY_EXPORT, &owner_tty(), confirmed(&src, &owner_tty(), body));
    assert_eq!(s, 200, "{ex}");
    assert_eq!(ex["count"], 1);
    assert!(!ex.to_string().contains(SENTINEL), "export response carries ciphertext only");
    let carry = ex["carryB64"].clone();
    // Another vault can't open it.
    let (s, v) = call(&other, CARRY_IMPORT, &owner(), json!({ "carryB64": carry }));
    assert_ne!(s, 200, "{v}");
    // Dry run first: names only, nothing written.
    let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["dryRun"], true);
    assert_eq!(v["secrets"][0]["name"], "STRIPE_KEY");
    assert!(!v.to_string().contains(SENTINEL));
    assert_eq!(dst.v.user_secret_count(), 0);
    let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry, "apply": true }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["imported"][0], "STRIPE_KEY");
    assert_eq!(dst.v.user_secret_count(), 1);
    // A second apply keeps what's there.
    let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry, "apply": true }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["imported"].as_array().expect("imported").len(), 0);
    // An agent without the switch can't import.
    let (s, v) = call(&dst, CARRY_IMPORT, &agent("ws1", false), json!({ "carryB64": carry }));
    assert_eq!(s, 403, "{v}");
}

/// CL12 regression: `k2 vault carry import` picks the target workspace by
/// id. A different workspace on the target with the same name never gets
/// the secrets: not by default, and not when a person names it.
#[test]
fn a_carry_import_matches_the_workspace_by_id_never_by_name() {
    use crate::vault_use_routes::{CARRY_EXPORT, CARRY_IMPORT, RECIPIENT};
    use k2_vault::{Kind, ListFilter, Namespace, PutRequest, Scope, ScopeKind, SecretBytes, SecretStore};
    crate::test_support::with_temp_home(|| {
        let root = TestDir::new("carry-by-id");
        let folder = format!("ca-sales-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let register = |parent: &str| {
            let p = root.path().join(parent).join(&folder);
            std::fs::create_dir_all(&p).expect("mkdir");
            let canon = dunce::canonicalize(&p).expect("canon").to_string_lossy().to_string();
            k2_core::projects_ops::projects_add_without_git(&canon).expect("register")
        };
        // Same folder name three times: an unrelated workspace that will be
        // on the target box, the agent on the old box, and its clone.
        let other = register("other");
        let source = register("source");
        let clone = register("clone");
        let other_name = crate::vault::workspace_label(&other.id);
        let clone_name = crate::vault::workspace_label(&clone.id);
        assert_eq!(crate::vault::workspace_id(&other_name).as_deref(), Some(other.id.as_str()), "the name token names the unrelated workspace");

        let src = vault();
        let mut r = PutRequest::new(Namespace::User, Scope::workspace(source.id.clone()), "STRIPE_KEY", Kind::ApiKey);
        r.hosts = vec!["https://api.stripe.com".into()];
        src.v.put(r, SecretBytes::from_slice(SENTINEL.as_bytes()), &Actor::Owner).expect("put");

        let in_scope = |t: &T, id: &str| -> usize {
            t.v.list(&ListFilter::default(), &Actor::System("test".into()))
                .expect("list")
                .into_iter()
                .filter(|m| m.namespace == Namespace::User && m.scope.kind == ScopeKind::Workspace && m.scope.id == id)
                .count()
        };
        let export = |dst: &T, target_ws: Option<&str>| -> Value {
            let (s, r) = call(dst, RECIPIENT, &owner(), Value::Null);
            assert_eq!(s, 200, "{r}");
            let mut body = json!({ "targetRecipient": r["recipient"], "targetVaultId": r["vaultId"], "workspaces": [source.path.clone()] });
            if let Some(t) = target_ws {
                body["targetWorkspaceId"] = json!(t);
            }
            let (s, ex) = call(&src, CARRY_EXPORT, &owner_tty(), confirmed(&src, &owner_tty(), body));
            assert_eq!(s, 200, "{ex}");
            assert_eq!(ex["count"], 1, "{ex}");
            assert!(!ex.to_string().contains(SENTINEL), "export response carries ciphertext only");
            ex["carryB64"].clone()
        };
        let dst = vault();
        let dst_bound = vault();
        let carry = export(&dst, None);
        let bound = export(&dst_bound, Some(&clone.id));
        // The target box: the source workspace isn't there.
        k2_core::projects_ops::projects_delete(&source.id).expect("drop the source row");

        // 1. Nothing named: the source id isn't here, so nothing lands (the
        //    old label match would have put it into `other`).
        let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry, "apply": true }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["imported"].as_array().expect("imported").len(), 0, "{v}");
        assert!(v["skipped"][0].as_str().expect("skip line").contains(&source.id), "{v}");
        assert_eq!(in_scope(&dst, &other.id), 0, "never the same-named workspace");

        // 2. A name alone is refused: the carry wasn't made for that id.
        for apply in [false, true] {
            let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry, "apply": apply, "workspace": other_name }));
            assert_eq!(s, 403, "{v}");
            assert_eq!(code(&v), "carry_workspace_by_name", "{v}");
            assert!(v["error"]["hint"].as_str().unwrap_or("").contains("--workspace"), "the refusal teaches the id flag: {v}");
        }
        assert_eq!(in_scope(&dst, &other.id), 0, "never the same-named workspace");

        // 3. By id: the dry run shows the resolved target id, then it lands.
        let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry, "workspace": clone.id }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["dryRun"], true);
        assert_eq!(v["secrets"][0]["targetWorkspaceId"], json!(clone.id), "{v}");
        assert_eq!(v["secrets"][0]["sourceWorkspaceId"], json!(source.id), "{v}");
        assert_eq!(in_scope(&dst, &clone.id), 0, "a dry run writes nothing");
        let (s, v) = call(&dst, CARRY_IMPORT, &owner(), json!({ "carryB64": carry, "apply": true, "workspace": clone.id }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["imported"], json!(["STRIPE_KEY"]), "{v}");
        assert!(!v.to_string().contains(SENTINEL));
        assert_eq!(in_scope(&dst, &clone.id), 1);
        assert_eq!(in_scope(&dst, &other.id), 0, "never the same-named workspace");

        // 4. A carry made for the clone's id: refused for another id or
        //    another workspace's name; the clone's own name is fine.
        let (s, v) = call(&dst_bound, CARRY_IMPORT, &owner(), json!({ "carryB64": bound, "apply": true, "workspace": other.id }));
        assert_eq!(s, 403, "{v}");
        assert_eq!(code(&v), "carry_for_another_workspace", "{v}");
        let (s, v) = call(&dst_bound, CARRY_IMPORT, &owner(), json!({ "carryB64": bound, "apply": true, "workspace": other_name }));
        assert_eq!(s, 403, "{v}");
        assert_eq!(code(&v), "carry_workspace_by_name", "{v}");
        assert_eq!(in_scope(&dst_bound, &other.id), 0, "never the same-named workspace");
        let (s, v) = call(&dst_bound, CARRY_IMPORT, &owner(), json!({ "carryB64": bound, "apply": true, "workspace": clone_name }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["imported"], json!(["STRIPE_KEY"]), "{v}");
        assert_eq!(in_scope(&dst_bound, &clone.id), 1);
        assert_eq!(in_scope(&dst_bound, &other.id), 0, "never the same-named workspace");

        k2_core::projects_ops::projects_delete(&other.id).expect("cleanup");
        k2_core::projects_ops::projects_delete(&clone.id).expect("cleanup");
    });
}

/// H21 follow-up: the switch is the gate. Without
/// "Allow managing server-wide secrets" no agent or shell tab reaches any
/// carry route (403 → `k2` exit 3), and nothing is sealed or written.
#[test]
fn every_carry_route_refuses_an_agent_without_the_switch() {
    use crate::vault_use_routes::{CARRY_EXPORT, CARRY_IMPORT, RECIPIENT};
    crate::test_support::with_temp_home(|| {
        let src = vault();
        let dst = vault();
        set_server(&src, "STRIPE_KEY", SENTINEL);
        let (s, r) = call(&dst, RECIPIENT, &owner(), Value::Null);
        assert_eq!(s, 200, "{r}");
        let export = json!({ "targetRecipient": r["recipient"], "targetVaultId": r["vaultId"], "server": ["STRIPE_KEY"] });
        let (s, ex) = call(&src, CARRY_EXPORT, &owner_tty(), confirmed(&src, &owner_tty(), export.clone()));
        assert_eq!(s, 200, "{ex}");
        let carry = ex["carryB64"].clone();
        for c in [agent("ws1", false), shell("ws1"), login(Role::Member)] {
            for (t, path, body) in [
                (&src, RECIPIENT, Value::Null),
                (&src, CARRY_EXPORT, export.clone()),
                (&dst, CARRY_IMPORT, json!({ "carryB64": carry })),
                (&dst, CARRY_IMPORT, json!({ "carryB64": carry, "apply": true })),
            ] {
                let (s, v) = call(t, path, &c, body);
                assert_eq!(s, 403, "{path} must refuse {:?}: {v}", c.actor);
                assert!(v.get("carryB64").is_none(), "{path} sealed something for {:?}: {v}", c.actor);
                assert!(!v.to_string().contains(SENTINEL), "{path} leaked the value: {v}");
            }
        }
        assert_eq!(dst.v.user_secret_count(), 0, "a refused import wrote secrets");
        let rows = src.v.audit(&Default::default(), &Actor::Owner).expect("audit");
        let stray: Vec<_> = rows.iter().filter(|r| r.action == "carry-export" && r.actor != "owner").collect();
        assert!(stray.is_empty(), "a refused export wrote carry rows: {stray:?}");
    });
}

/// A carry export is people only: an agent WITH "Allow managing server-wide
/// secrets", and a K2 shell tab with it, are refused (403 owner_only, `k2`
/// exit 3), nothing is sealed and no carry row is written. The export is no
/// agent verb. The agent may still import a carry a person exported.
#[test]
fn a_carry_export_is_for_people_even_with_the_switch() {
    use crate::vault_use_routes::{CARRY_EXPORT, CARRY_IMPORT, RECIPIENT};
    crate::test_support::with_temp_home(|| {
        let src = vault();
        let dst = vault();
        set_server(&src, "STRIPE_KEY", SENTINEL);
        set_server(&src, "OPENAI_KEY", "k2test_CARRY_OPENAI_77aa66bb55cc");
        let it = agent("ws1", true);
        let shell_it = VaultCaller {
            actor: Actor::Agent(AgentActor { workspace_id: "ws1".into(), session_id: Some("sess-s".into()), shell: true, vault_manage: true }),
            channel: Channel::Plain,
            session_id: Some("sess-s".into()),
        };
        let (s, r) = call(&dst, RECIPIENT, &it, Value::Null);
        assert_eq!(s, 200, "the target's recipient is still the agent's to read: {r}");
        let body = json!({ "targetRecipient": r["recipient"], "targetVaultId": r["vaultId"], "server": ["STRIPE_KEY", "OPENAI_KEY"] });
        for c in [it.clone(), shell_it] {
            let (s, v) = call(&src, CARRY_EXPORT, &c, body.clone());
            assert_eq!((s, code(&v)), (403, "owner_only"), "{:?}: {v}", c.actor);
            assert!(v.get("carryB64").is_none(), "sealed something for {:?}: {v}", c.actor);
            assert!(!v.to_string().contains(SENTINEL), "leaked the value: {v}");
        }
        let rows = src.v.audit(&Default::default(), &Actor::Owner).expect("audit");
        let carry: Vec<_> = rows.iter().filter(|r| r.action == "carry-export").collect();
        assert!(carry.is_empty(), "a refused export wrote carry rows: {carry:?}");
        assert!(!crate::session_token::is_agent_verb(CARRY_EXPORT), "the export is no agent verb");
        assert!(crate::session_token::is_agent_verb(CARRY_IMPORT), "the import still is");

        // A person exports (with the confirm); the agent with the switch
        // imports it.
        let (s, ex) = call(&src, CARRY_EXPORT, &owner_tty(), confirmed(&src, &owner_tty(), body));
        assert_eq!(s, 200, "{ex}");
        assert_eq!(ex["count"], 2, "{ex}");
        let (s, v) = call(&dst, CARRY_IMPORT, &agent("ws2", true), json!({ "carryB64": ex["carryB64"], "apply": true }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(dst.v.user_secret_count(), 2);
    });
}

/// People carry with the vault confirm, on every transport, as the box
/// move's export: a person at a terminal outside K2 (the vault socket), an
/// Admin login, and the owner token (the K2 app) with the confirm; the H21
/// audit row names them.
#[test]
fn people_carry_with_the_confirm_and_are_named_in_the_audit() {
    use crate::vault_use_routes::{CARRY_EXPORT, RECIPIENT};
    crate::test_support::with_temp_home(|| {
        let src = vault();
        let dst = vault();
        set_server(&src, "STRIPE_KEY", SENTINEL);
        let (s, r) = call(&dst, RECIPIENT, &owner(), Value::Null);
        assert_eq!(s, 200, "{r}");
        let body = json!({ "targetRecipient": r["recipient"], "targetVaultId": r["vaultId"], "server": ["STRIPE_KEY"] });
        for (c, who) in [(owner_tty(), "owner"), (login(Role::Admin), "connect:lee"), (owner(), "owner")] {
            let (s, ex) = call(&src, CARRY_EXPORT, &c, confirmed(&src, &c, body.clone()));
            assert_eq!(s, 200, "{who}: {ex}");
            assert_eq!(ex["count"], 1, "{who}: {ex}");
            let rows = src.v.audit(&Default::default(), &Actor::Owner).expect("audit");
            let summary = rows
                .iter()
                .find(|r| r.action == "carry-export" && r.secret_id.is_none() && r.actor == who)
                .unwrap_or_else(|| panic!("no carry-export summary for {who}: {rows:?}"));
            assert_eq!(summary.count, 1);
        }
    });
}

/// A carry export needs a person and the vault confirm on every transport
/// (the vault socket, TCP with a token, a cell socket): the owner token
/// alone (a non-person over TCP) is refused; a person without the confirm
/// is asked for it; a confirm for another target vault, or one already
/// spent, is refused; a passport is refused even with a person's token.
/// Nothing is sealed and no carry row is written for any of them.
#[test]
fn a_carry_export_needs_a_person_and_the_confirm() {
    use crate::vault_use_routes::{CARRY_EXPORT, RECIPIENT};
    crate::test_support::with_temp_home(|| {
        let src = vault();
        let dst = vault();
        set_server(&src, "STRIPE_KEY", SENTINEL);
        let (s, r) = call(&dst, RECIPIENT, &owner(), Value::Null);
        assert_eq!(s, 200, "{r}");
        let body = json!({ "targetRecipient": r["recipient"], "targetVaultId": r["vaultId"], "server": ["STRIPE_KEY"] });
        let refused = |c: &VaultCaller, b: Value, want: &str| {
            let (s, v) = call(&src, CARRY_EXPORT, c, b);
            assert_eq!((s, code(&v)), (403, want), "{:?}: {v}", c.actor);
            assert!(v.get("carryB64").is_none(), "sealed something for {:?}: {v}", c.actor);
            assert!(!v.to_string().contains(SENTINEL), "{v}");
        };
        // The owner token alone (TCP, a cell socket, the vault socket with
        // no terminal): no person, no confirm.
        refused(&owner(), body.clone(), "person_required");
        // A person without the confirm: asked for it.
        refused(&owner_tty(), body.clone(), "vault_confirm_required");
        refused(&login(Role::Admin), body.clone(), "vault_confirm_required");
        // A confirm bound to another target vault.
        let mut other = body.clone();
        other["confirmToken"] = json!(carry_token(&src, &owner_tty(), "another-vault"));
        refused(&owner_tty(), other, "vault_confirm_required");
        // A passport, even carrying a person's token.
        let mut stolen = body.clone();
        stolen["confirmToken"] = json!(carry_token(&src, &owner_tty(), r["vaultId"].as_str().unwrap()));
        refused(&agent("ws1", true), stolen.clone(), "owner_only");
        // A vault-socket peer that takes no person step (a daemon with
        // no-new-privileges and no agent identity), even with its own
        // confirm.
        let theirs = confirmed(&src, &owner(), body.clone());
        let b = theirs.to_string().into_bytes();
        let r = handle_on(&src.v, CARRY_EXPORT, Ok(owner()), &b, &HashMap::new(), "vault.sock", Some(crate::vault::human::NO_PERSON_STEPS));
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!((&r.status[..3], code(&v)), ("403", "person_required"), "{v}");
        assert!(v.get("carryB64").is_none(), "{v}");
        // A confirm is spent once.
        let ok = confirmed(&src, &owner_tty(), body.clone());
        let (s, v) = call(&src, CARRY_EXPORT, &owner_tty(), ok.clone());
        assert_eq!(s, 200, "{v}");
        let (s, v) = call(&src, CARRY_EXPORT, &owner_tty(), ok);
        assert_eq!(s, 403, "a spent confirm: {v}");
        let rows = src.v.audit(&Default::default(), &Actor::Owner).expect("audit");
        let carry = rows.iter().filter(|r| r.action == "carry-export" && r.secret_id.is_none()).count();
        assert_eq!(carry, 1, "only the confirmed export wrote a carry row: {rows:?}");
    });
}

#[test]
fn restoring_a_backup_is_for_people_and_checks_before_replacing() {
    use crate::vault_use_routes::BACKUP;
    let src = vault();
    set_server(&src, "STRIPE_KEY", SENTINEL);
    let phrase = set_up_recovery(&src);
    let words: Vec<&str> = phrase.split(' ').collect();
    let out = TestDir::new("backup-out");
    let (s, v) = call(&src, BACKUP, &agent("ws1", true), json!({ "destDir": out.path() }));
    assert_eq!(s, 403, "agents don't take backups over the routes: {v}");
    // 0.47.0: the app writes a backup with no confirm (ciphertext only).
    let app_out = TestDir::new("backup-app");
    let (s, v) = call(&src, BACKUP, &owner(), json!({ "destDir": app_out.path() }));
    assert_eq!(s, 200, "the owner token needs no confirm for a backup: {v}");
    let (s, v) = call(&src, BACKUP, &owner_tty(), json!({ "destDir": out.path() }));
    assert_eq!(s, 200, "{v}");
    let snap = std::fs::read(out.path().join("vault.db")).expect("snapshot");
    assert!(!snap.windows(SENTINEL.len()).any(|w| w == SENTINEL.as_bytes()));

    let dst = vault();
    let restore = |c: &VaultCaller, body: Value| call(&dst, RESTORE, c, body);
    let base = json!({ "fromDir": out.path(), "holder": "recovery", "phrase": phrase, "dryRun": true });
    let (s, v) = restore(&agent("ws1", true), base.clone());
    assert_eq!(s, 403, "{v}");
    let (s, v) = restore(&owner(), base.clone());
    assert_eq!(s, 403, "a person at a terminal only: {v}");
    let (s, v) = restore(&owner_tty(), base.clone());
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["vaultId"].as_str().expect("vaultId"), src.v.vault_id());
    assert_eq!(v["secrets"], 1);
    let mut wrong = base.clone();
    let mut w2: Vec<&str> = words.clone();
    w2.swap(0, 1);
    wrong["phrase"] = json!(w2.join(" "));
    let (s, v) = restore(&owner_tty(), wrong);
    assert_ne!(s, 200, "{v}");
    // This box already holds a secret: no silent replace.
    set_server(&dst, "OTHER", "x");
    let mut apply = base.clone();
    apply["dryRun"] = json!(false);
    let (s, v) = restore(&owner_tty(), apply);
    assert_eq!(s, 409, "{v}");
    assert_eq!(code(&v), "vault_not_empty");
}

/// A3 (V2): `proxy` is a delivery a request can name now that the listener
/// and spawn env exist. Flipped from the refusal test, on purpose.
#[test]
fn proxy_delivery_is_accepted() {
    assert_eq!(request_delivery("proxy").expect("proxy").as_str(), "proxy");
    for d in ["fetch", "file", "env", "api"] {
        assert_eq!(request_delivery(d).expect(d).as_str(), d);
    }
    assert!(request_delivery("nonsense").is_err());
}

/// The doctor's own name rule is wider than `is_sensitive_name` (which
/// stays strict: it gates publish bindings and App installs).
#[test]
fn the_doctor_flags_secret_looking_names_and_skips_public_ones() {
    for n in [
        "STRIPE_SECRET_KEY",
        "SUPABASE_SERVICE_ROLE_KEY",
        "NPM_TOKEN_ALAKAZAMLABS",
        "OPENAI_API_KEY",
        "API_KEY",
        "GITHUB_TOKEN",
        "WEBHOOK_SECRET",
        "CLIENT_SECRET_ID",
        "DB_PASSWORD",
        "PASSWORD",
        "SSH_PRIVATE_KEY",
        "JWT_KEY",
        "DATABASE_URL",
        "PG_DSN",
        "sentry_dsn",
        "stripe_secret_key",
    ] {
        assert!(doctor_flags_name(n), "the doctor must flag {n}");
    }
    for n in [
        "NEXT_PUBLIC_SUPABASE_URL",
        "NEXT_PUBLIC_API_KEY",
        "NEXT_PUBLIC_STRIPE_TOKEN",
        "STRIPE_PUBLISHABLE_KEY",
        "SUPABASE_ANON_KEY",
        "PORT",
        "NODE_ENV",
        "LOG_LEVEL",
        "PUBLIC_URL",
        "KEYBOARD_LAYOUT",
        "MONKEY",
    ] {
        assert!(!doctor_flags_name(n), "the doctor must not flag {n}");
    }
    // The strict rule is unchanged: these three still don't match it, so
    // publish bindings and App installs that use them keep working.
    for n in ["STRIPE_SECRET_KEY", "SUPABASE_SERVICE_ROLE_KEY", "NPM_TOKEN_ALAKAZAMLABS"] {
        assert!(!k2_vault::delivery::is_sensitive_name(n), "is_sensitive_name must stay strict for {n}");
    }
}

#[test]
fn the_doctor_reads_env_text_and_skips_references_and_empty_values() {
    let text = "\
# comment
export STRIPE_SECRET_KEY=\"k2test_live_value\"
SUPABASE_SERVICE_ROLE_KEY='k2test-role'
NPM_TOKEN_ALAKAZAMLABS=k2test-npm
NEXT_PUBLIC_SUPABASE_ANON_KEY=k2test-public
SUPABASE_ANON_KEY=k2test-anon
OPENAI_API_KEY=k2v://ws/demo/OPENAI_API_KEY
EMPTY_TOKEN=
PORT=3000
";
    assert_eq!(plaintext_env_names(text), vec!["STRIPE_SECRET_KEY", "SUPABASE_SERVICE_ROLE_KEY", "NPM_TOKEN_ALAKAZAMLABS"]);
}

#[test]
fn the_doctor_says_which_names_it_checks() {
    let t = vault();
    for c in [owner(), agent("ws1", false)] {
        let (s, v) = call(&t, DOCTOR, &c, Value::Null);
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["checkedNames"].as_str().expect("checkedNames"), DOCTOR_CHECKED_NAMES, "{v}");
    }
    for part in ["*SECRET*", "*TOKEN*", "*PASSWORD*", "*_KEY", "DATABASE_URL", "*_DSN", "NEXT_PUBLIC_*", "*_PUBLISHABLE_KEY", "*_ANON_KEY"] {
        assert!(DOCTOR_CHECKED_NAMES.contains(part), "the line names {part}");
    }
}

fn put_system(t: &T, name: &str) {
    let mut req = PutRequest::new(Namespace::System, Scope::server(), name, Kind::Password);
    req.default_delivery = Some(Delivery::None);
    t.v.put(req, SecretBytes::from_slice(b"k2test-system-value"), &Actor::System("test".into())).expect("put system");
}

/// `k2 vault list --system` from an agent: K2's own secrets stay hidden
/// (names too), and the answer says how many and why instead of an empty
/// list that contradicts `status`.
#[test]
fn list_system_tells_an_agent_how_many_are_hidden_and_why() {
    let t = vault();
    put_system(&t, "mail-k2test-1");
    put_system(&t, "pg-k2test-2");
    let mut sys = HashMap::new();
    sys.insert("system".to_string(), "1".to_string());
    let (s, v) = call_p(&t, LIST, &agent("ws1", false), Value::Null, sys.clone());
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["secrets"].as_array().expect("secrets").len(), 0, "{v}");
    assert_eq!(v["systemHidden"]["count"].as_u64().expect("count"), 2, "{v}");
    assert_eq!(v["systemHidden"]["why"].as_str().expect("why"), SYSTEM_HIDDEN_WHY);
    assert!(!v.to_string().contains("mail-k2test-1"), "no names for an agent: {v}");
    // Without --system nothing about them is said.
    let (s, v) = call(&t, LIST, &agent("ws1", false), Value::Null);
    assert_eq!(s, 200, "{v}");
    assert!(v.get("systemHidden").is_none(), "{v}");
    // The owner and an Admin see the names; nothing is hidden from them.
    for c in [owner(), login(Role::Admin)] {
        let (s, v) = call_p(&t, LIST, &c, Value::Null, sys.clone());
        assert_eq!(s, 200, "{v}");
        let names: Vec<&str> = v["secrets"].as_array().expect("secrets").iter().map(|m| m["name"].as_str().expect("name")).collect();
        assert_eq!(names, vec!["mail-k2test-1", "pg-k2test-2"], "{v}");
        assert!(v.get("systemHidden").is_none(), "{v}");
        assert!(!v.to_string().contains("k2test-system-value"), "never a value: {v}");
    }
    // A Member is hidden from like an agent.
    let (s, v) = call_p(&t, LIST, &login(Role::Member), Value::Null, sys);
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["systemHidden"]["count"].as_u64().expect("count"), 2, "{v}");
}

/// `k2 vault grant NAME --env-name X` without `--as` is an env grant (and
/// `--file-name` a file grant), not a fetch grant with an unused name.
#[test]
fn a_grant_with_an_env_or_file_name_delivers_that_way() {
    let t = vault();
    let a = agent("ws1", false);
    let (s, v) = call(&t, SET, &a, json!({ "name": "GITHUB_CLI", "kind": "oauth_token", "valueB64": b64("k2test-gh-token") }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["secret"]["defaultDelivery"], "fetch", "{v}");
    let grant = |body: Value| {
        let (s, v) = call(&t, GRANT, &a, body);
        assert_eq!(s, 200, "{v}");
        v["grant"].clone()
    };
    let g = grant(json!({ "name": "GITHUB_CLI", "to": "session:sess-9", "envName": "GH_TOKEN" }));
    assert_eq!(g["delivery"], "env", "{g}");
    assert_eq!(g["envName"], "GH_TOKEN", "{g}");
    let g = grant(json!({ "name": "GITHUB_CLI", "to": "session:sess-9", "fileName": "gh.token" }));
    assert_eq!(g["delivery"], "file", "{g}");
    // An explicit --as still wins; no name keeps the secret's default.
    let g = grant(json!({ "name": "GITHUB_CLI", "to": "session:sess-9", "as": "file", "envName": "GH_TOKEN" }));
    assert_eq!(g["delivery"], "file", "{g}");
    let g = grant(json!({ "name": "GITHUB_CLI", "to": "session:sess-9" }));
    assert_eq!(g["delivery"], "fetch", "{g}");
}

#[test]
fn rows_from_a_newer_k2_are_skipped_and_reported_in_status_and_doctor() {
    let dir = TestDir::new("routes-r2");
    let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
    let open = || Arc::new(LocalVault::open(dir.path().join("vault"), ks.clone(), OpenOptions { kdf: KdfCost::Floor }).expect("open"));
    let t = T { _dir: TestDir::new("routes-r2-a"), v: open() };
    set_server(&t, "OLD_KEY", "k2test-old-value-123456");
    set_server(&t, "NEW_KEY", "k2test-new-value-123456");
    drop(t);
    let c = rusqlite::Connection::open(dir.path().join("vault/vault.db")).expect("db");
    c.execute("UPDATE secret SET default_delivery = 'zz_newer_delivery' WHERE name = 'NEW_KEY'", []).expect("edit");
    drop(c);
    let t = T { _dir: TestDir::new("routes-r2-b"), v: open() };

    let (s, v) = call(&t, LIST, &owner(), Value::Null);
    assert_eq!(s, 200, "list must not fail on a newer row: {v}");
    let names: Vec<&str> = v["secrets"].as_array().expect("secrets").iter().map(|m| m["name"].as_str().expect("name")).collect();
    assert_eq!(names, vec!["OLD_KEY"], "{v}");

    let (s, v) = call(&t, STATUS, &owner(), Value::Null);
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["counts"]["newerSecrets"], 1, "{v}");
    assert_eq!(v["tamper"], "ok", "{v}");
    let line = v["newerRows"].as_str().expect("newerRows");
    assert!(line.starts_with(&format!("1 secret needs a newer {}", k2_core::brand::PRODUCT_NAME)), "{v}");

    let (s, v) = call(&t, DOCTOR, &owner(), Value::Null);
    assert_eq!(s, 200, "{v}");
    let f = v["findings"].as_array().expect("findings").iter().find(|f| f["code"] == "needs_newer_k2").expect("needs_newer_k2 finding");
    assert_eq!(f["level"], "warning", "{v}");

    let mut p = HashMap::new();
    p.insert("name".to_string(), "NEW_KEY".to_string());
    let (s, v) = call_p(&t, SHOW, &owner(), Value::Null, p);
    assert_eq!(s, 409, "{v}");
    assert_eq!(code(&v), "vault_needs_newer_k2", "{v}");
}

#[test]
fn the_newer_rows_line_counts_secrets_and_shares() {
    let mut c = k2_vault::vault::Counts::default();
    assert!(newer_rows_line(&c).is_none());
    c.newer_secrets = 2;
    c.newer_grants = 1;
    let l = newer_rows_line(&c).expect("line");
    assert!(l.starts_with(&format!("2 secrets and 1 share need a newer {}", k2_core::brand::PRODUCT_NAME)), "{l}");
}

fn write(p: &std::path::Path, text: &str) {
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

#[test]
fn the_doctor_reads_one_level_of_subfolders_and_skips_build_folders() {
    let t = TestDir::new("doctor-tree");
    let ws = t.path().join("ws");
    write(&ws.join(".env"), "STRIPE_SECRET_KEY=k2test-top\n");
    write(&ws.join("clone/.env.local"), "SUPABASE_SERVICE_ROLE_KEY=k2test-role\n");
    write(&ws.join("node_modules/x/.env"), "API_KEY=k2test-nm\n");
    write(&ws.join("node_modules/.env"), "API_KEY=k2test-nm\n");
    write(&ws.join(".git/.env"), "API_KEY=k2test-git\n");
    write(&ws.join("target/.env"), "API_KEY=k2test-target\n");
    write(&ws.join("clone/deeper/.env"), "API_KEY=k2test-deep\n");
    write(&ws.join("clone/.env.example"), "API_KEY=k2test-example\n");
    write(&ws.join("clone/.env.k2"), "API_KEY=k2test-k2\n");
    k2_core::test_env::symlink(ws.join("clone"), ws.join("linked")).expect("symlink");
    let scan = scan_env_files(&[ws.clone()]);
    assert_eq!(scan.stopped_after, None);
    let mut paths: Vec<String> = scan.files.iter().map(|f| f.path.trim_start_matches(&ws.display().to_string()).replace('\\', "/")).collect();
    paths.sort();
    assert_eq!(paths, vec!["/.env".to_string(), "/clone/.env.local".to_string()], "{scan:?}");
}

#[test]
fn the_doctor_stops_at_its_file_cap() {
    let t = TestDir::new("doctor-cap");
    let ws = t.path().join("ws");
    for i in 0..(ENV_SCAN_MAX_FILES + 1) {
        write(&ws.join(format!("c{i:03}/.env")), "PORT=1\n");
    }
    write(&ws.join("zzz/.env"), "API_KEY=k2test-after-cap\n");
    let scan = scan_env_files(&[ws.clone()]);
    assert_eq!(scan.stopped_after, Some(ENV_SCAN_MAX_FILES), "the 201st file stops the scan");
    assert!(scan.files.is_empty(), "nothing after the cap is read: {scan:?}");
}

#[test]
fn the_doctor_flags_a_provider_key_under_a_harmless_name_by_provider() {
    let stripe = k2_vault::inject::preset("stripe").expect("stripe").prefixes[0];
    let value = format!("{stripe}k2testvalue");
    let text = format!("HARMLESS={value}\nPORT=3000\nNEXT_PUBLIC_X={value}\nREF=k2v://ws/demo/X\n");
    let (names, by_value) = plaintext_env_findings(&text);
    assert!(names.is_empty(), "{names:?}");
    assert_eq!(by_value, vec![("HARMLESS".to_string(), "Stripe".to_string()), ("NEXT_PUBLIC_X".to_string(), "Stripe".to_string())]);
    // The doctor's message names the provider and the name, never the value.
    let t = TestDir::new("doctor-value");
    let ws = t.path().join("ws");
    write(&ws.join(".env"), &text);
    let scan = scan_env_files(&[ws]);
    assert_eq!(scan.files.len(), 1);
    assert!(!format!("{:?}", scan.files[0]).contains("k2testvalue"));
}

#[test]
fn the_doctor_lists_cli_credential_files() {
    let t = TestDir::new("doctor-home");
    let home = t.path().join("home");
    let ws = t.path().join("ws");
    std::fs::create_dir_all(&ws).expect("ws");
    // Nothing there: nothing listed.
    assert!(cli_credential_files(&home, &[ws.clone()]).is_empty());
    write(&home.join(".npmrc"), "//registry.npmjs.org/:_authToken=${NPM_TOKEN}\n");
    assert!(cli_credential_files(&home, &[ws.clone()]).is_empty(), "a ${{…}} reference isn't flagged");
    write(&home.join(".npmrc"), "//registry.npmjs.org/:_authToken=k2test-npm-literal\n");
    write(&home.join(".config/gh/hosts.yml"), "github.com:\n    oauth_token: k2test-gh\n    user: x\n");
    write(&home.join(".local/share/com.vercel.cli/auth.json"), "{\"token\":\"k2test-vercel\"}");
    write(&ws.join("ovh.conf"), "[ovh-eu]\napplication_key=a\napplication_secret=k2test-ovh\nconsumer_key=c\n");
    write(&home.join(".ssh/id_ed25519"), "-----BEGIN OPENSSH PRIVATE KEY-----\nk2test\n-----END OPENSSH PRIVATE KEY-----\n");
    write(&home.join(".ssh/id_ed25519.pub"), "ssh-ed25519 AAAA k2test\n");
    let found = cli_credential_files(&home, &[ws.clone()]);
    let ends: Vec<String> = found.iter().map(|f| f.path.replace('\\', "/").rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/")).collect();
    assert_eq!(ends, vec!["gh/hosts.yml", "com.vercel.cli/auth.json", "home/.npmrc", "ws/ovh.conf", ".ssh/id_ed25519"], "{found:?}");
    for f in &found {
        assert!(!f.message.contains("k2test"), "never the value: {}", f.message);
        assert!(f.message.contains(&format!("{} ", k2_core::brand::CLI_NAME)), "names a recipe: {}", f.message);
    }
}

/// Round 2 (14): the doctor warns before a downgrade to 0.46.3 once agent
/// delivery, job grants or signed secrets exist.
#[test]
fn the_doctor_warns_against_a_downgrade_once_newer_rows_exist() {
    use k2_vault::vault::DowngradeBlockers;
    assert!(downgrade_finding(&DowngradeBlockers::default()).is_none());
    let f = downgrade_finding(&DowngradeBlockers { agent: 2, job_grants: 1, signed: 0 }).expect("finding");
    assert_eq!(f["code"], "downgrade_breaks_0463");
    assert_eq!(f["level"], "warning");
    let m = f["message"].as_str().expect("message");
    assert!(m.contains("0.46.3") && m.contains("2 with agent delivery") && m.contains("1 job grant(s)"), "{m}");
    assert!(!m.contains("signed secret"), "{m}");
    let s = downgrade_finding(&DowngradeBlockers { agent: 0, job_grants: 0, signed: 3 }).expect("signed");
    let m = s["message"].as_str().expect("message");
    assert!(m.contains("3 signed secret(s)") && m.contains("Bearer") && !m.contains("job grants"), "{m}");
}

/// R8 review fix 3: an IT agent can't grant a server secret to ANY session
/// of its own workspace (a sidecar, its pinned chat, a heartbeat session),
/// nor to a session K2 can't place; another workspace's session is fine.
#[test]
fn it_agents_cant_grant_server_secrets_to_any_own_workspace_session() {
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    set_server(&t, "FLEET", "k2test-fleet-0123456789abcdef");
    let it = agent("it-ws", true);
    let mint = |ws: &str| {
        let sid = k2_core::session::SessionId::new();
        crate::session_token::mint_session_token(
            &sid,
            &sid.to_string(),
            crate::session_token::HookPrincipal { workspace_uuid: ws.into(), agent_address: "sidecar".into() },
            crate::session_token::CredMode::default(),
            crate::session_token::Provider::default(),
        );
        sid.to_string()
    };
    let own_sidecar = mint("it-ws");
    let other = mint("sales-ws");
    assert_eq!(crate::session_token::workspace_for_session(&own_sidecar).as_deref(), Some("it-ws"));
    let g = |to: String| json!({ "name": "FLEET", "scope": "server", "to": to, "as": "fetch" });
    let (s, v) = call(&t, GRANT, &it, g(format!("session:{own_sidecar}")));
    assert_eq!((s, code(&v)), (403, "vault_self_grant"), "own workspace's other session: {v}");
    let (s, v) = call(&t, GRANT, &it, g("session:not-a-known-session".into()));
    assert_eq!((s, code(&v)), (403, "vault_self_grant"), "unknown session fails closed: {v}");
    let (s, v) = call(&t, GRANT, &it, g(format!("session:{other}")));
    assert_eq!(s, 200, "another workspace's session: {v}");
    // The owner is never limited by this.
    let (s, v) = call(&t, GRANT, &owner(), g(format!("session:{own_sidecar}")));
    assert_eq!(s, 200, "{v}");
    // A plain session-scope grant of the IT agent's OWN workspace secret
    // to its sidecar is untouched by the server rule.
    let r = session_self_grant(&it.actor, k2_vault::ScopeKind::Workspace, Some("it-ws".into()));
    assert!(r.is_ok(), "{r:?}");
}

/// VU-B1 (0.46.6): who can open the vault (the backup key) is a person's
/// call with a confirm (0.47.0: the person's own, never the vault
/// password). Agents and the owner token alone are refused, the change is
/// audited by fingerprint, and status lists every holder.
#[test]
fn backup_key_needs_a_person_and_a_confirm() {
    use crate::vault_use_routes::{BACKUP_KEY_CONFIRM, BACKUP_RECIPIENT};
    let t = vault();
    // Once a recovery key is confirmed (before that:
    // `backup_key_before_recovery_needs_presence`).
    set_up_recovery(&t);
    let base = t.v.status().holders.len();
    let key = k2_vault::agefmt::Identity::generate().recipient();
    let (age, fp) = (key.encode(), key.fingerprint());
    let add = json!({ "recipient": age });
    // Agents (with vault manage, too) and a K2 shell tab: refused.
    for c in [agent("ws1", true), shell("ws1")] {
        let (s, v) = call(&t, BACKUP_RECIPIENT, &c, add.clone());
        assert_eq!((s, code(&v)), (403, "owner_only"), "{v}");
    }
    // The owner token alone (agents can read it): refused, not requestable.
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner(), add.clone());
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").ends_with("It can't be requested."), "{v}");
    // A peer on the vault socket that failed the person check: refused.
    let r = handle_on(
        &t.v,
        BACKUP_RECIPIENT,
        Ok(owner()),
        add.to_string().as_bytes(),
        &HashMap::new(),
        "vault.sock",
        Some("runs inside K2 (a K2 terminal or agent)"),
    );
    assert!(r.status.starts_with("403") && r.body.contains("person_required") && r.body.contains("It can't be requested."), "{}", r.body);
    // An Admin login is a person but not the owner.
    let (s, v) = call(&t, BACKUP_RECIPIENT, &login(Role::Admin), add.clone());
    assert_eq!((s, code(&v)), (403, "owner_only"), "{v}");
    // A person without a confirm: refused too.
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), add.clone());
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    assert_eq!(t.v.status().holders.len(), base, "nothing added");
    // A confirm for another key doesn't count; a bad binding is refused.
    let _la = LocalAuth::approving();
    let other = k2_vault::agefmt::Identity::generate().recipient().encode();
    let confirm = |sid: &str| {
        let (s, v) = call(
            &t,
            CONFIRM_FINISH,
            &owner_tty(),
            json!({ "action": BACKUP_KEY_CONFIRM, "secretId": sid, "method": "local-auth" }),
        );
        assert_eq!(s, 200, "{v}");
        v["token"].as_str().expect("token").to_string()
    };
    let wrong = confirm(&format!("add:{other}"));
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": age, "confirmToken": wrong }));
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "bound to the key: {v}");
    let (s, v) = call(
        &t,
        CONFIRM_FINISH,
        &owner_tty(),
        json!({ "action": BACKUP_KEY_CONFIRM, "secretId": "add:not-a-key", "method": "local-auth" }),
    );
    assert_eq!(s, 400, "{v}");
    // A person with a confirm: added.
    let tok = confirm(&format!("add:{age}"));
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": age, "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["fingerprint"], fp);
    let (s, _) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": age, "confirmToken": tok }));
    assert_eq!(s, 403, "single use");
    // Audited: who, and the fingerprint (never key material).
    let rows = t.v.audit(&Default::default(), &Actor::Owner).expect("audit");
    let row = rows.iter().find(|r| r.action == "wrap").expect("a wrap row");
    assert_eq!((row.actor.as_str(), row.outcome.as_str()), ("owner", "ok:backup"));
    assert_eq!(row.consumer.as_deref(), Some(format!("confirmed:{fp}").as_str()));
    assert!(!serde_json::to_string(&rows).expect("json").contains(&age), "no recipient key in the audit");
    // Status lists the holders by kind and fingerprint, to agents too.
    let (s, v) = call(&t, STATUS, &agent("ws1", false), Value::Null);
    assert_eq!(s, 200, "{v}");
    let hs = v["holders"].as_array().expect("holders");
    assert_eq!(hs.len(), base + 1, "{v}");
    assert_eq!(hs[0]["kind"], "box");
    let b = hs.iter().find(|h| h["kind"] == "backup").unwrap_or_else(|| panic!("a backup holder: {v}"));
    assert_eq!(b["fingerprint"].as_str(), Some(fp.as_str()));
    // The K2 app (owner token) with a person's confirm: removes it.
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner(), json!({ "remove": true }));
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    let (s, v) = call(
        &t,
        CONFIRM_FINISH,
        &owner(),
        json!({ "action": BACKUP_KEY_CONFIRM, "secretId": format!("remove:{fp}"), "method": "local-auth" }),
    );
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner(), json!({ "remove": true, "confirmToken": v["token"] }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["removed"], fp);
    assert_eq!(t.v.status().holders.len(), base);
    let rows = t.v.audit(&Default::default(), &Actor::Owner).expect("audit");
    assert!(rows.iter().any(|r| r.action == "unwrap" && r.consumer.as_deref() == Some(format!("confirmed:{fp}").as_str())), "{rows:?}");
    assert!(t.v.unconfirmed_holders().expect("check").is_empty());
}

/// VU-B1: a backup key added before 0.46.6 without a confirm is named by
/// the doctor and in one owner notice, and is never removed for you.
#[test]
fn doctor_and_boot_flag_a_backup_key_added_without_a_confirm() {
    let t = vault();
    let planted = k2_vault::agefmt::Identity::generate().recipient();
    let fp = planted.fingerprint();
    t.v.add_wrap_unconfirmed_for_test("backup", &planted, &Actor::Owner).expect("plant");
    let (s, v) = call(&t, DOCTOR, &owner(), Value::Null);
    assert_eq!(s, 200, "{v}");
    let f = v["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|f| f["code"] == "vault_holder_unconfirmed")
        .unwrap_or_else(|| panic!("no unconfirmed-holder finding: {v}"))
        .clone();
    assert_eq!((f["holder"].as_str(), f["fingerprint"].as_str(), f["addedBy"].as_str()), (Some("backup"), Some(fp.as_str()), Some("owner")));
    assert!(f["message"].as_str().expect("message").contains(&format!("{} vault backup key remove", k2_core::brand::CLI_NAME)), "{f}");
    // One notice, once.
    crate::vault_use_routes::HOLDER_NOTICES.with(|n| n.borrow_mut().clear());
    assert_eq!(crate::vault_use_routes::notice_unconfirmed_holders(&t.v), 1);
    assert_eq!(crate::vault_use_routes::notice_unconfirmed_holders(&t.v), 0, "told once");
    let notices = crate::vault_use_routes::HOLDER_NOTICES.with(|n| n.borrow().clone());
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains(&fp), "{}", notices[0]);
    // Still there: the owner decides.
    assert_eq!(t.v.status().holders.len(), 2);
    let (_, v) = call(&t, DOCTOR, &owner(), Value::Null);
    assert!(v.to_string().contains("vault_holder_unconfirmed"), "still reported until removed: {v}");
}

/// VU-B1 item 5, 0.47.0: a vault snapshot is the owner's
/// (the owner token, an owner login, the owner at a terminal) with no
/// confirm: it is ciphertext, useless without the recovery or backup key.
/// Agents, an Admin login and a vault-socket peer that failed the person
/// check are still refused. Bite: put the confirm back in
/// `vault_use_routes::backup` → the app's backup answers 403.
#[test]
fn a_vault_backup_is_the_owners_with_no_confirm() {
    use crate::vault_use_routes::BACKUP;
    let t = vault();
    let out = TestDir::new("backup-out");
    let dir = std::fs::canonicalize(out.path()).expect("canon").display().to_string();
    let body = json!({ "destDir": dir });
    for c in [agent("ws1", true), shell("ws1")] {
        let (s, v) = call(&t, BACKUP, &c, body.clone());
        assert_eq!((s, code(&v)), (403, "owner_only"), "{v}");
    }
    let (s, v) = call(&t, BACKUP, &login(Role::Admin), body.clone());
    assert_eq!((s, code(&v)), (403, "owner_only"), "{v}");
    let r = handle_on(&t.v, BACKUP, Ok(owner()), body.to_string().as_bytes(), &HashMap::new(), "vault.sock", Some("runs inside K2 (a K2 terminal or agent)"));
    assert!(r.status.starts_with("403") && r.body.contains("person_required"), "{}", r.body);
    assert!(!out.path().join("vault.db").exists());
    // The app, no token.
    let (s, v) = call(&t, BACKUP, &owner(), body);
    assert_eq!(s, 200, "{v}");
    assert!(out.path().join("vault.db").is_file());
    // A person from their own terminal, and an owner login.
    for (tag, c) in [("backup-tty", owner_tty()), ("backup-login", login(Role::Owner))] {
        let o = TestDir::new(tag);
        let (s, v) = call(&t, BACKUP, &c, json!({ "destDir": o.path().display().to_string() }));
        assert_eq!(s, 200, "{tag}: {v}");
        assert!(o.path().join("vault.db").is_file(), "{tag}");
    }
}

/// VC-B2: the owner token alone can't hand out a value someone can read
/// (`file`, `env`, `api`): it needs a person's confirm, the same as reveal,
/// bound to that secret and used once. A grant that never shows the value
/// (fetch: K2 adds it to the request) still needs none, and a Connect
/// Admin (a person signed in with a password) is unchanged.
#[test]
fn a_readable_grant_from_the_owner_token_needs_a_confirm() {
    let t = vault();
    set_server(&t, "A", SENTINEL);
    set_server(&t, "B", "other-value-123");
    let g = |name: &str, d: &str| json!({ "name": name, "scope": "server", "to": "ws:*", "as": d });
    for d in ["env", "file"] {
        let (s, v) = call(&t, GRANT, &owner(), g("A", d));
        assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{d}: {v}");
        let (s, v) = call(&t, GRANT, &owner_tty(), g("A", d));
        assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "the vault socket confirms too ({d}): {v}");
    }
    assert!(
        t.v.grants(&k2_vault::Selector::user(k2_vault::Scope::server(), "A"), &Actor::Owner).expect("grants").is_empty(),
        "nothing was granted"
    );
    // Use, never see: no confirm.
    let (s, v) = call(&t, GRANT, &owner(), g("A", "fetch"));
    assert_eq!(s, 200, "a fetch grant: {v}");
    assert_eq!(v["grant"]["delivery"], "fetch");
    // A person with a confirm bound to A.
    let _la = LocalAuth::approving();
    let id = |n: &str| t.v.meta(&k2_vault::Selector::user(k2_vault::Scope::server(), n), &Actor::Owner).expect("meta").id;
    let confirm = |action: &str, sid: &str| {
        let (s, v) = call(
            &t,
            CONFIRM_FINISH,
            &owner(),
            json!({ "action": action, "secretId": sid, "method": "local-auth" }),
        );
        assert_eq!(s, 200, "{v}");
        v["token"].as_str().expect("token").to_string()
    };
    let with = |name: &str, d: &str, tok: &str| {
        let mut b = g(name, d);
        b["confirmToken"] = json!(tok);
        b
    };
    // Bound to A: B is refused (and the token burns).
    let tok = confirm(GRANT_READ_CONFIRM_ACTION, &id("A"));
    let (s, v) = call(&t, GRANT, &owner(), with("B", "env", &tok));
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    let (s, v) = call(&t, GRANT, &owner(), with("A", "env", &tok));
    assert_eq!(s, 403, "single use: {v}");
    // A reveal confirm isn't a grant confirm.
    let tok = confirm("reveal", &id("A"));
    let (s, v) = call(&t, GRANT, &owner(), with("A", "env", &tok));
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    let tok = confirm(GRANT_READ_CONFIRM_ACTION, &id("A"));
    let (s, v) = call(&t, GRANT, &owner(), with("A", "env", &tok));
    assert_eq!(s, 200, "a person confirmed: {v}");
    assert_eq!(v["grant"]["delivery"], "env", "{v}");
    // A Connect Admin shares without one (the login is the person check).
    let (s, v) = call(&t, GRANT, &login(Role::Admin), g("B", "env"));
    assert_eq!(s, 200, "{v}");
    assert!(!grant_needs_confirm(&Actor::Owner, k2_vault::Namespace::User, k2_vault::Delivery::Agent), "ssh-agent signs, never shows");
    assert!(!grant_needs_confirm(&Actor::Owner, k2_vault::Namespace::User, k2_vault::Delivery::Proxy));
    assert!(grant_needs_confirm(&Actor::Owner, k2_vault::Namespace::User, k2_vault::Delivery::Api));
    assert!(!grant_needs_confirm(&Actor::Owner, k2_vault::Namespace::System, k2_vault::Delivery::Env), "K2's own: never granted by people");
    assert!(!grant_needs_confirm(&Actor::System("adopt".into()), k2_vault::Namespace::User, k2_vault::Delivery::Env));
}

/// K2 Cores field report (2026-10-28). A person gave MPC_PROGRESS_PIN
/// (a Thread secret card: its workspace's scope, person-given) and the
/// agent asked K2 to hand it to its own `--cmd` service.
///
/// - #1: the agent's share is refused (`can_loosen`: a person gave it), and
///   the hint names the command the owner runs (Settings → Vault can't
///   share with a service).
/// - #3, the security check: an explicit `--scope` skips nothing for an
///   agent; only the owner token got through, and that now needs a
///   person's confirm (VC-B2). Nothing is shared on the way.
/// - #2: with no `--scope` the owner token looks in server scope; the
///   "no such secret" names the scope that has it, to callers who can see
///   it only.
#[test]
fn a_person_given_secret_reaches_a_service_only_through_a_person() {
    use k2_vault::{Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore, Selector};
    crate::test_support::with_temp_home(|| {
        let root = TestDir::new("svc-share");
        let folder = format!("k2c-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let p = root.path().join(&folder);
        std::fs::create_dir_all(&p).expect("mkdir");
        let canon = dunce::canonicalize(&p).expect("canon").to_string_lossy().to_string();
        let ws = k2_core::projects_ops::projects_add_without_git(&canon).expect("register");
        let label = crate::vault::workspace_label(&ws.id);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('svc-mpc', ?1, 'mpc-progress', 'node s.js', '/', 8791, 'local', 'running')",
                rusqlite::params![ws.id],
            )
            .expect("service");
        }
        let t = vault();
        let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws.id.clone()), "MPC_PROGRESS_PIN", Kind::Password);
        r.default_delivery = Some(Delivery::Env);
        r.delivery_ceiling = Some(Delivery::Env);
        r.human_given_override = Some(true);
        r.origin = "thread:card-1".into();
        t.v.put(r, SecretBytes::from_slice(b"4242"), &Actor::Login { username: "rosita".into(), role: Role::Owner }).expect("put");
        let sel = Selector::user(Scope::workspace(ws.id.clone()), "MPC_PROGRESS_PIN");
        let share = |c: &VaultCaller, scoped: bool| {
            let mut b = json!({ "name": "MPC_PROGRESS_PIN", "to": "service:mpc-progress", "as": "env", "envName": "MPC_PROGRESS_PIN" });
            if scoped {
                b["scope"] = json!("workspace");
                b["workspace"] = json!(label.clone());
            }
            call(&t, GRANT, c, b)
        };
        let a = agent(&ws.id, false);

        // #1
        let (s, v) = share(&a, false);
        assert_eq!((s, code(&v)), (403, "vault_owner_confirm_required"), "{v}");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.starts_with("a person gave this secret, so an agent can't widen"), "{hint}");
        assert!(
            hint.ends_with(&format!(
                "default scope is server): {} publish secret add mpc-progress MPC_PROGRESS_PIN --scope ws:{label} --as env --env-name MPC_PROGRESS_PIN",
                k2_core::brand::CLI_NAME
            )),
            "{hint}"
        );
        assert!(!hint.contains("change it in Settings → Vault"), "a service share can't be made there: {hint}");
        assert!(hint.contains(&format!("ask the owner or an Admin to run this in their own terminal (Terminal or iTerm, not a {} terminal", k2_core::brand::PRODUCT_NAME)), "{hint}");

        // #3: the same share with an explicit --scope, from the agent.
        let (s, v) = share(&a, true);
        assert_eq!((s, code(&v)), (403, "vault_owner_confirm_required"), "an explicit scope skips nothing: {v}");
        // An agent of another workspace can't name it at all.
        let (s, v) = share(&agent("ws-other", false), true);
        assert_eq!(s / 100, 4, "{v}");
        // The owner token (what `k2` falls back to with no K2 session in
        // its environment): a person confirms first (VC-B2).
        let (s, v) = share(&owner(), true);
        assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
        assert!(t.v.grants(&sel, &Actor::Owner).expect("grants").is_empty(), "nothing was shared");

        // #2: the owner token with no --scope looks in server scope.
        let want = format!("no such secret MPC_PROGRESS_PIN in the server scope; found in ws:{label}: pass --scope ws:{label}");
        let (s, v) = share(&owner(), false);
        assert_eq!((s, code(&v)), (404, "not_found"), "{v}");
        assert_eq!(v["error"]["hint"].as_str(), Some(want.as_str()), "{v}");
        let mut q = HashMap::new();
        q.insert("name".to_string(), "MPC_PROGRESS_PIN".to_string());
        let (s, v) = call_p(&t, SHOW, &owner(), Value::Null, q.clone());
        assert_eq!((s, v["error"]["hint"].as_str()), (404, Some(want.as_str())), "{v}");
        // The agent finds it with no --scope (its own workspace).
        let (s, v) = call_p(&t, SHOW, &a, Value::Null, q.clone());
        assert_eq!(s, 200, "{v}");
        // Another workspace's agent: a plain not_found, never the scope.
        let (s, v) = call_p(&t, SHOW, &agent("ws-other", false), Value::Null, q);
        assert_eq!((s, v["error"]["hint"].as_str()), (404, Some("no such secret")), "{v}");
    });
}

/// "no such secret" names another scope only when the caller can see the
/// secret there: an agent sees a server secret once it's granted to it.
#[test]
fn not_found_names_only_scopes_the_caller_can_see() {
    crate::test_support::with_temp_home(|| {
        let t = vault();
        set_server(&t, "SHARED_KEY", SENTINEL);
        let a = agent("ws1", false);
        let mut q = HashMap::new();
        q.insert("name".to_string(), "SHARED_KEY".to_string());
        let (s, v) = call_p(&t, SHOW, &a, Value::Null, q.clone());
        assert_eq!((s, v["error"]["hint"].as_str()), (404, Some("no such secret")), "not granted: {v}");
        let (s, v) = call(&t, GRANT, &owner(), json!({ "name": "SHARED_KEY", "scope": "server", "to": "ws:*", "as": "fetch" }));
        assert_eq!(s, 200, "{v}");
        let (s, v) = call_p(&t, SHOW, &a, Value::Null, q.clone());
        assert_eq!(
            (s, v["error"]["hint"].as_str()),
            (404, Some("no such secret SHARED_KEY in the ws:ws1 scope; found in server: pass --scope server")),
            "{v}"
        );
        q.insert("scope".to_string(), "server".to_string());
        let (s, v) = call_p(&t, SHOW, &a, Value::Null, q);
        assert_eq!(s, 200, "{v}");
    });
}

/// Voice rooms PRD v1.9 §2.7: `k2 vault reveal sew-launch-key --scope
/// engine:sew` is the vault's normal reveal for Sew's launch key: the
/// owner token or an Owner login, with a confirm bound to it. An Admin is
/// refused even with its own confirm; a Member or an agent never gets a
/// value; Sew's other engine secrets stay never shown; a bad engine scope
/// is refused.
#[test]
fn the_sew_launch_key_reveals_by_engine_scope_to_the_owner_only() {
    let t = vault();
    let mut req = PutRequest::new(Namespace::System, Scope::engine("sew"), "sew-launch-key", Kind::Password);
    req.default_delivery = Some(Delivery::None);
    req.delivery_ceiling = Some(Delivery::None);
    t.v.put(req, SecretBytes::from_slice(SENTINEL.as_bytes()), &Actor::System("sew".into())).expect("put launch key");
    t.v.engine_ensure("sew", "db-password", k2_vault::engine::Gen::Random32).expect("engine secret");
    let id = t.v.meta(&k2_vault::Selector::system(Scope::engine("sew"), "sew-launch-key"), &Actor::Owner).expect("meta").id;
    let sel = json!({ "name": "sew-launch-key", "scope": "engine:sew" });
    let with_tok = |tok: String| {
        let mut b = sel.clone();
        b["confirmToken"] = json!(tok);
        b
    };
    // The owner token, with a confirm bound to this secret.
    let tok = t.v.confirm.mint("reveal", Some(&id), "owner", "vault-password");
    let (s, v) = call(&t, REVEAL, &owner(), with_tok(tok));
    assert_eq!(s, 200, "{v}");
    let got = base64::engine::general_purpose::STANDARD.decode(v["valueB64"].as_str().expect("b64")).expect("decode");
    assert_eq!(got, SENTINEL.as_bytes());
    // An Owner login, with its own confirm.
    let tok = t.v.confirm.mint("reveal", Some(&id), "connect:lee", "connect-password");
    let (s, v) = call(&t, REVEAL, &login(Role::Owner), with_tok(tok));
    assert_eq!(s, 200, "{v}");
    // An Admin, even with its own confirm.
    let tok = t.v.confirm.mint("reveal", Some(&id), "connect:lee", "connect-password");
    let (s, v) = call(&t, REVEAL, &login(Role::Admin), with_tok(tok));
    assert_eq!((s, code(&v)), (403, "vault_owner_required"), "{v}");
    assert!(v.get("valueB64").is_none(), "{v}");
    // A Member and an agent get no value.
    let (s, v) = call(&t, REVEAL, &login(Role::Member), sel.clone());
    assert_eq!(s, 403, "{v}");
    let (s, v) = call(&t, REVEAL, &agent("ws1", true), sel.clone());
    assert_eq!(s, 403, "{v}");
    // Sew's other engine secrets stay never shown, even to the owner.
    let db_id = t.v.meta(&k2_vault::Selector::system(Scope::engine("sew"), "db-password"), &Actor::Owner).expect("meta").id;
    let tok = t.v.confirm.mint("reveal", Some(&db_id), "owner", "vault-password");
    let (s, v) = call(&t, REVEAL, &owner(), json!({ "name": "db-password", "scope": "engine:sew", "confirmToken": tok }));
    assert_eq!((s, code(&v)), (403, "vault_system_namespace"), "{v}");
    // A bad engine name is refused before any lookup.
    for bad in ["engine:", "engine:../sew", "engine:Sew"] {
        let (s, v) = call(&t, REVEAL, &owner(), json!({ "name": "sew-launch-key", "scope": bad }));
        assert_eq!((s, code(&v)), (400, "bad_scope"), "{bad}: {v}");
    }
}

/// `t` from now, give or take a minute (the route stamps its own now).
fn about(at: &Value, from: chrono::DateTime<chrono::Utc>, secs: i64) {
    let s = at.as_str().unwrap_or_else(|| panic!("no time: {at}"));
    let got = chrono::DateTime::parse_from_rfc3339(s).unwrap_or_else(|e| panic!("{s}: {e}")).with_timezone(&chrono::Utc);
    let want = from + chrono::Duration::seconds(secs);
    assert!((got - want).num_seconds().abs() <= 60, "ends {got}, want about {want}");
}

/// The secret's grants as `k2 vault show` lists them, asked by the agent
/// whose workspace holds it.
fn shown_grants(t: &T, name: &str) -> Vec<Value> {
    let mut p = HashMap::new();
    p.insert("name".to_string(), name.to_string());
    let (s, v) = call_p(t, SHOW, &agent("ws1", false), Value::Null, p);
    assert_eq!(s, 200, "{v}");
    v["grants"].as_array().expect("grants").clone()
}

/// V9 (prd-vault-for-agents-v1 §7.1): `k2 vault grant --ttl 2h` ends the
/// share by itself. Before 0.46.11 the CLI parsed --ttl and never sent it,
/// and the route had no `ttl`: a share the agent thought was time-boxed
/// stayed for good. Now `ttl` (as typed, `k2_vault::duration`) becomes the
/// grant's `expiresAt`; bad words, or `ttl` with `expiresAt`, are refused
/// and nothing is shared.
#[test]
fn a_grant_with_a_ttl_ends_by_itself() {
    let t = vault();
    let a = agent("ws1", false);
    let (s, v) = call(&t, SET, &a, json!({ "name": "OVH_KEY", "hosts": ["eu.api.ovh.com"], "valueB64": b64("k2test-ovh-key") }));
    assert_eq!(s, 200, "{v}");
    let now = chrono::Utc::now();
    let (s, v) = call(&t, GRANT, &a, json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "ttl": "2h" }));
    assert_eq!(s, 200, "{v}");
    about(&v["grant"]["expiresAt"], now, 2 * 3600);
    let g = shown_grants(&t, "OVH_KEY");
    assert_eq!(g.len(), 1, "{g:?}");
    about(&g[0]["expiresAt"], now, 2 * 3600);
    // Seconds as a number work too (an older script's form).
    let (s, v) = call(&t, GRANT, &a, json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "ttl": 90 }));
    assert_eq!(s, 200, "{v}");
    about(&v["grant"]["expiresAt"], now, 90);
    // Refused, and the share stays as it was (90 s from now).
    for body in [
        json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "ttl": "soon" }),
        json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "ttl": "0" }),
        json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "ttl": "2w" }),
        json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "ttl": "2h", "expiresAt": "2030-01-01T00:00:00Z" }),
    ] {
        let (s, v) = call(&t, GRANT, &a, body.clone());
        assert_eq!((s, code(&v)), (400, "bad_ttl"), "{body}: {v}");
    }
    let g = shown_grants(&t, "OVH_KEY");
    assert_eq!(g.len(), 1, "{g:?}");
    about(&g[0]["expiresAt"], now, 90);
    // No ttl: no end, as before; expiresAt alone still works.
    let (s, v) = call(&t, GRANT, &a, json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch" }));
    assert_eq!(s, 200, "{v}");
    assert!(v["grant"]["expiresAt"].is_null(), "{v}");
    let (s, v) = call(&t, GRANT, &a, json!({ "name": "OVH_KEY", "to": "session:sess-9", "as": "fetch", "expiresAt": "2030-01-01T00:00:00Z" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["grant"]["expiresAt"], "2030-01-01T00:00:00Z", "{v}");
}

/// X4: `k2 vault set --scope session --ttl 2h` sends the words as typed
/// (the CLI used to crash in Python `int()`); the daemon parses them. The
/// older CLI's `ttlSecs` still works; a bad `ttl` is refused, not ignored.
#[test]
fn set_takes_a_session_ttl_as_typed() {
    let t = vault();
    let a = agent("ws1", false);
    let now = chrono::Utc::now();
    let (s, v) = call(&t, SET, &a, json!({ "name": "CODE_A", "scope": "session", "ttl": "2h", "valueB64": b64("k2test-a") }));
    assert_eq!(s, 200, "{v}");
    about(&v["secret"]["expiresAt"], now, 2 * 3600);
    let (s, v) = call(&t, SET, &a, json!({ "name": "CODE_B", "scope": "session", "ttlSecs": 600, "valueB64": b64("k2test-b") }));
    assert_eq!(s, 200, "{v}");
    about(&v["secret"]["expiresAt"], now, 600);
    for bad in [json!({ "ttl": "soon" }), json!({ "ttl": "2h", "ttlSecs": 60 })] {
        let mut body = json!({ "name": "CODE_C", "scope": "session", "valueB64": b64("k2test-c") });
        for (k, val) in bad.as_object().expect("object") {
            body[k] = val.clone();
        }
        let (s, v) = call(&t, SET, &a, body);
        assert_eq!((s, code(&v)), (400, "bad_ttl"), "{bad}: {v}");
    }
}

/// §3.3 (V6): `set --scope session --ttl` is cut to 7 days, as cards are,
/// and the answer says so.
#[test]
fn a_session_secrets_ttl_is_cut_at_seven_days() {
    let t = vault();
    let a = agent("ws1", false);
    let now = chrono::Utc::now();
    let (s, v) = call(&t, SET, &a, json!({ "name": "CODE_LONG", "scope": "session", "ttl": "30d", "valueB64": b64("k2test-long") }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["ttlCut"], true, "{v}");
    assert_eq!(v["ttlNote"], "kept for 7 d (the most for one session)", "{v}");
    about(&v["secret"]["expiresAt"], now, 7 * 24 * 3600);
    let (s, v) = call(&t, SET, &a, json!({ "name": "CODE_SHORT", "scope": "session", "ttl": "2h", "valueB64": b64("k2test-short") }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["ttlCut"], false, "{v}");
}

/// X4: `k2 vault file` and `env-file` take `ttl` as typed; a bad one is
/// refused before anything is written (it used to be dropped for the 60 s
/// default, and `file` refused non-digits in the CLI only).
#[test]
fn use_files_refuse_a_bad_ttl_before_writing() {
    let t = vault();
    let a = agent("ws1", false);
    for path in [crate::vault_use_routes::FILE, crate::vault_use_routes::ENV_FILE] {
        let body = if path == crate::vault_use_routes::FILE {
            json!({ "secret": "NOPE", "ttl": "soon" })
        } else {
            json!({ "secrets": ["NOPE"], "ttl": "soon" })
        };
        let (s, v) = call(&t, path, &a, body);
        assert_eq!((s, code(&v)), (400, "bad_ttl"), "{path}: {v}");
    }
}

// ── the vault's first-setup steps: this computer's own user check ──

fn assert_presence_required(s: u16, v: &Value, what: &str) {
    assert_eq!((s, code(v)), (403, presence::CODE), "{what}: {v}");
}

/// The Owner logins a test makes (a fresh connect store per test).
fn owner_login(name: &str, pw: &str) -> VaultCaller {
    k2_core::connect_users::add_user(name, pw).expect("add_user");
    k2_core::connect_users::set_role(name, k2_core::connect_users::Role::Owner).expect("owner");
    VaultCaller { actor: Actor::Login { username: name.into(), role: Role::Owner }, channel: Channel::Login, session_id: None }
}

fn admin_login(name: &str, pw: &str) -> VaultCaller {
    k2_core::connect_users::add_user(name, pw).expect("add_user");
    k2_core::connect_users::set_role(name, k2_core::connect_users::Role::Admin).expect("admin");
    VaultCaller { actor: Actor::Login { username: name.into(), role: Role::Admin }, channel: Channel::Login, session_id: None }
}

/// 0.47.0: only an Owner sets up the vault, in one form:
/// the new vault password and the Owner's own sign-in password together,
/// one call, no confirm sheet. An Owner login uses its own password; the
/// owner token (the app, `k2 vault` on the server) an Owner login's; a
/// wrong one is refused and sets nothing. Admins, Members and agents get
/// "Only an Owner can set up the vault." Bite: drop the Owner check or the
/// password check in `confirm_password_set` and an Admin, or a wrong
/// password, sets it here.
#[test]
fn only_an_owner_sets_up_the_vault_with_their_own_password_in_one_form() {
    let _home = crate::test_support::TempHome::new();
    let rosa = owner_login("rosa", "rosas sign-in pw");
    let adam = admin_login("adam", "adams sign-in pw");
    // Admins, Members and agents: the one plain line, nothing set, even
    // with a right password.
    let t = vault();
    for c in [adam.clone(), login(Role::Member)] {
        let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "correct horse battery", "ownerPassword": "adams sign-in pw" }));
        assert_eq!((s, code(&v)), (403, "owner_only"), "{c:?}: {v}");
        assert_eq!(v["error"]["hint"], json!(ONLY_AN_OWNER), "{v}");
    }
    // Agents and shell tabs are turned away before the route, as owner_only.
    for c in [agent("ws-1", true), shell("ws-1")] {
        let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "correct horse battery", "ownerPassword": "adams sign-in pw" }));
        assert_eq!((s, code(&v)), (403, "owner_only"), "{c:?}: {v}");
    }
    assert!(!t.v.has_confirm_password());
    // An Owner login: no password, a wrong one, then its own.
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &rosa, json!({ "password": "correct horse battery" }));
    assert_eq!((s, code(&v)), (400, "owner_password_required"), "{v}");
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &rosa, json!({ "password": "correct horse battery", "ownerPassword": "wrong password!!" }));
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    assert!(!t.v.has_confirm_password(), "a wrong password sets nothing");
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &rosa, json!({ "password": "correct horse battery", "ownerPassword": "rosas sign-in pw" }));
    assert_eq!(s, 200, "{v}");
    assert!(t.v.has_confirm_password());
    // The owner token (the app, or the CLI on the vault socket): the Owner
    // login's password in the same form; a wrong one is refused.
    // (Wrong passwords count toward rosa's sign-in lockout: they are tried
    // once, from the owner token over TCP.)
    for (i, c) in [owner(), owner_tty()].into_iter().enumerate() {
        let t = vault();
        let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "correct horse battery" }));
        assert_eq!((s, code(&v)), (400, "owner_password_required"), "{c:?} alone: {v}");
        if i == 0 {
            let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "correct horse battery", "ownerPassword": "wrong password!!" }));
            assert_eq!((s, code(&v)), (403, "confirm_failed"), "{c:?}: {v}");
            assert!(!t.v.has_confirm_password());
        }
        let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "correct horse battery", "ownerPassword": "rosas sign-in pw" }));
        assert_eq!(s, 200, "{c:?}: {v}");
        assert!(t.v.has_confirm_password());
        assert!(v.get("ownerLoginCreated").is_none(), "{v}");
        // Changing it: the same one form, never the old vault password.
        if i == 0 {
            let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "another horse battery", "ownerPassword": "correct horse battery" }));
            assert_eq!((s, code(&v)), (403, "confirm_failed"), "the vault password is no check: {v}");
        }
        let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &c, json!({ "password": "another horse battery", "ownerPassword": "rosas sign-in pw" }));
        assert_eq!(s, 200, "{v}");
    }
    // Two Owner logins: the owner token names which one.
    owner_login("lee", "lees sign-in pw");
    let t = vault();
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner(), json!({ "password": "correct horse battery", "ownerPassword": "lees sign-in pw" }));
    assert_eq!((s, code(&v)), (400, "owner_login_required"), "{v}");
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner(), json!({ "password": "correct horse battery", "ownerPassword": "lees sign-in pw", "ownerLogin": "rosa" }));
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "rosa's password, not lee's: {v}");
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner(), json!({ "password": "correct horse battery", "ownerPassword": "lees sign-in pw", "ownerLogin": "lee" }));
    assert_eq!(s, 200, "{v}");
}

/// A brand-new server (no Owner login yet, e.g. a headless Linux box): the
/// same one form makes the Owner login with the sign-in password the person
/// types, and sets the vault password, so setup never dead-ends. Bite: drop
/// the no-Owner branch in `owner_password_check` and this answers 400 with
/// nothing set.
#[test]
fn a_brand_new_server_sets_up_the_vault_and_its_owner_login_in_one_form() {
    let _home = crate::test_support::TempHome::new();
    assert!(presence::owner_logins().is_empty());
    let t = vault();
    // The status tells the form what to show: no Owner login yet.
    let (s, v) = call(&t, STATUS, &owner_tty(), json!({}));
    assert_eq!(s, 200, "{v}");
    let p = k2_core::connect_users::get_policy();
    assert_eq!(
        v["setupForm"],
        json!({
            "mayAnswer": true,
            "ownerLogins": [],
            "minPasswordLen": p.min_length,
            "passwordRules": { "minLen": p.min_length, "needsNumber": p.require_number, "needsUpper": p.require_uppercase, "needsSymbol": p.require_special },
            "passwordRulesText": password_rules_text(&p),
            "minVaultPasswordLen": k2_vault::confirm::MIN_PASSWORD_LEN,
        }),
        "{v}"
    );
    let (_, v) = call(&t, STATUS, &login(Role::Admin), json!({}));
    assert_eq!(v["setupForm"], json!({ "mayAnswer": false, "why": ONLY_AN_OWNER, "whyOwnerNames": [] }), "{v}");
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner_tty(), json!({ "password": "correct horse battery", "ownerPassword": "my sign-in pw 1" }));
    assert_eq!((s, code(&v)), (400, "owner_login_needed"), "{v}");
    assert!(!t.v.has_confirm_password());
    let (s, v) = call(
        &t,
        CONFIRM_PASSWORD_SET,
        &owner_tty(),
        json!({ "password": "correct horse battery", "ownerPassword": "correct horse battery", "ownerLogin": "rosa" }),
    );
    assert_eq!((s, code(&v)), (400, "bad_request"), "the two passwords must differ: {v}");
    assert!(presence::owner_logins().is_empty());
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner_tty(), json!({ "password": "correct horse battery", "ownerPassword": "my sign-in pw 1", "ownerLogin": "rosa" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["ownerLoginCreated"], json!("rosa"), "{v}");
    assert!(t.v.has_confirm_password());
    assert_eq!(presence::owner_logins(), vec!["rosa".to_string()]);
    let (_, v) = call(&t, STATUS, &owner(), json!({}));
    assert_eq!(v["setupForm"]["ownerLogins"], json!(["rosa"]), "{v}");
    assert!(matches!(k2_core::connect_users::check_and_record("rosa", "my sign-in pw 1"), k2_core::connect_users::LoginOutcome::Ok));
}

/// `setupForm` (0.47.0): an Owner login is listed alone (it answers with
/// its own password, so the web app shows no picker); a signed-in Admin is
/// told which Owners to ask, a Member and an agent never get names; while
/// the password check is locked the form gets `lockoutSeconds`. Bite: list
/// every Owner for a login, give names to a Member, or drop the lock read,
/// and this fails.
#[test]
fn the_setup_form_names_the_signed_in_owner_and_who_to_ask() {
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    let rosa = owner_login("rosa", "rosas sign-in pw");
    owner_login("sam", "sams sign-in pw");
    let adam = admin_login("adam", "adams sign-in pw");
    let form = |c: &VaultCaller| {
        let (s, v) = call(&t, STATUS, c, json!({}));
        assert_eq!(s, 200, "{v}");
        v["setupForm"].clone()
    };
    // The web app (an Owner login): only itself.
    assert_eq!(form(&rosa)["ownerLogins"], json!(["rosa"]));
    // The app's owner token: every Owner login.
    assert_eq!(form(&owner())["ownerLogins"], json!(["rosa", "sam"]));
    // A signed-in Admin: who to ask.
    let f = form(&adam);
    assert_eq!((f["mayAnswer"].as_bool(), f["whyOwnerNames"].clone()), (Some(false), json!(["rosa", "sam"])), "{f}");
    // A Member and an agent: the line, never names.
    for c in [login(Role::Member), agent("ws-1", true)] {
        let (s, v) = call(&t, STATUS, &c, json!({}));
        if s == 200 {
            assert!(v["setupForm"].get("whyOwnerNames").is_none(), "{c:?}: {v}");
            assert_eq!(v["setupForm"]["mayAnswer"], json!(false), "{c:?}: {v}");
        }
    }
    // No lock: no lockoutSeconds. Five wrong passwords lock rosa's sign-in.
    assert!(form(&rosa).get("lockoutSeconds").is_none());
    for _ in 0..k2_core::connect_users::LOCKOUT_THRESHOLD {
        let _ = call(&t, CONFIRM_PASSWORD_SET, &rosa, json!({ "password": "correct horse battery", "ownerPassword": "wrong password!!" }));
    }
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &rosa, json!({ "password": "correct horse battery", "ownerPassword": "rosas sign-in pw" }));
    assert_eq!((s, code(&v)), (429, "confirm_locked"), "{v}");
    // The refusal carries the wait too, so the form needn't re-read status.
    let in_refusal = v["error"]["lockoutSeconds"].as_u64().expect("lockoutSeconds in the 429");
    let secs = form(&rosa)["lockoutSeconds"].as_u64().expect("lockoutSeconds while locked");
    assert!(secs >= 1 && in_refusal >= 1, "{secs} {in_refusal}");
    assert!(in_refusal.abs_diff(secs) <= 2, "the same wait: {in_refusal} vs {secs}");
    assert!(!t.v.has_confirm_password());
}

/// The sign-in password rules go to the form up front (`passwordRules` and
/// one plain line), following the server's policy. Bite: drop a rule from
/// `setup_form` and its flag stays false here.
#[test]
fn the_setup_form_says_the_sign_in_password_rules_up_front() {
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    let mut p = k2_core::connect_users::get_policy();
    p.min_length = 12;
    p.require_number = true;
    p.require_uppercase = true;
    p.require_special = false;
    k2_core::connect_users::set_policy(p).expect("policy");
    let (s, v) = call(&t, STATUS, &owner(), json!({}));
    assert_eq!(s, 200, "{v}");
    let f = &v["setupForm"];
    assert_eq!(f["passwordRules"], json!({ "minLen": 12, "needsNumber": true, "needsUpper": true, "needsSymbol": false }), "{f}");
    assert_eq!(f["minPasswordLen"], json!(12), "{f}");
    assert_eq!(f["passwordRulesText"], json!("12 characters or more, with a number and a capital letter"), "{f}");
    let mut p = k2_core::connect_users::get_policy();
    p.require_special = true;
    k2_core::connect_users::set_policy(p).expect("policy");
    let (_, v) = call(&t, STATUS, &owner(), json!({}));
    assert_eq!(v["setupForm"]["passwordRules"]["needsSymbol"], json!(true));
    assert_eq!(v["setupForm"]["passwordRulesText"], json!("12 characters or more, with a number, a capital letter and a symbol"));
}

/// 0.47.0: no confirm takes the vault password, for any action and any
/// caller; a login's own sign-in password is offered and the vault
/// password never is. Bite: let `confirm_check_as` take "vault-password"
/// again → a token comes back here.
#[test]
fn every_confirm_refuses_the_vault_password() {
    let t = vault();
    t.v.set_confirm_password("correct horse battery", &Actor::Owner).expect("vault password");
    for action in ["reveal", "rekey", "kek-rotate", "restore", "recovery-rotate"] {
        for c in [owner(), owner_tty(), login(Role::Owner), login(Role::Admin)] {
            let (s, v) = call(&t, CONFIRM_FINISH, &c, json!({ "action": action, "secretId": "x", "method": "vault-password", "password": "correct horse battery" }));
            assert_eq!((s, code(&v)), (400, "bad_method"), "{action} as {c:?}: {v}");
            assert!(v["error"]["hint"].as_str().expect("hint").contains("not the vault password"), "{v}");
        }
    }
    // What a login is offered: its own sign-in password, never the vault one.
    let (s, v) = call(&t, CONFIRM_START, &login(Role::Owner), json!({ "action": "reveal", "secretId": "x" }));
    assert_eq!(s, 200, "{v}");
    let methods: Vec<&str> = v["methods"].as_array().expect("methods").iter().filter_map(Value::as_str).collect();
    assert_eq!(methods, vec!["connect-password"], "{v}");
}

#[test]
fn recovery_words_before_a_confirmed_key_need_presence() {
    let t = vault();
    let _p = Presence::approving();
    for c in [owner_tty(), login(Role::Owner)] {
        let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &c, json!({}));
        assert_presence_required(s, &v, "show-once");
        let (s, v) = call(&t, RECOVERY_ROTATE, &c, json!({}));
        assert_presence_required(s, &v, "rotate with nothing to rotate");
    }
    assert_eq!(t.v.status().recovery, "unconfirmed");
    // A confirm minted by the vault password isn't this computer's check.
    t.v.set_confirm_password("correct horse battery", &Actor::Owner).expect("vault password");
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": presence::RECOVERY_SETUP, "method": "vault-password", "password": "correct horse battery" }));
    assert_eq!((s, code(&v)), (400, "bad_method"), "{v}");
    // With the check: shown once, and finished with the words.
    let tok = presence_token(&t, &owner_tty(), presence::RECOVERY_SETUP, None);
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner_tty(), json!({ "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    let words: Vec<String> = v["phrase"].as_str().expect("phrase").split(' ').map(str::to_string).collect();
    // recovery/confirm finishes only a show-once this daemon handed out.
    let (s, v2) = call(&t, RECOVERY_CONFIRM, &owner_tty(), json!({ "id": "made-up", "words": [words[2], words[10], words[19]] }));
    assert_eq!((s, code(&v2)), (409, "recovery_expired"), "{v2}");
    let (s, v2) = call(&t, RECOVERY_CONFIRM, &owner_tty(), json!({ "id": v["id"], "words": [words[2], words[10], words[19]] }));
    assert_eq!(s, 200, "{v2}");
    assert_eq!(t.v.status().recovery, "confirmed");
}

/// 0.47.0: a backup before a recovery key is confirmed no
/// longer takes this computer's own check (it is ciphertext). Bite: put
/// the `BACKUP_EXPORT_INITIAL` check back in `vault_use_routes::backup` →
/// the first backup here answers `vault_presence_required`.
#[test]
fn a_backup_before_recovery_takes_no_presence_check() {
    use crate::vault_use_routes::BACKUP;
    let t = vault();
    // This computer offers no check: none is asked for.
    let _p = Presence::offers(None, false);
    assert_eq!(t.v.status().recovery, "unconfirmed");
    for (tag, c) in [("first-tty", owner_tty()), ("first-login", login(Role::Owner)), ("first-app", owner())] {
        let out = TestDir::new(tag);
        let (s, v) = call(&t, BACKUP, &c, json!({ "destDir": out.path().display().to_string() }));
        assert_eq!(s, 200, "{tag}: {v}");
        assert!(out.path().join("vault.db").is_file(), "{tag}");
    }
    // The owner's own process on the vault socket with no terminal (a
    // crontab).
    let out = TestDir::new("first-cron");
    let body = json!({ "destDir": out.path().display().to_string() });
    let r = handle_on(&t.v, BACKUP, Ok(owner()), body.to_string().as_bytes(), &HashMap::new(), "vault.sock", None);
    assert!(r.status.starts_with("200"), "{}", r.body);
    assert_eq!(t.v.status().recovery, "unconfirmed", "nothing set up along the way");
}

/// A proof from this computer's own check works for its own step only,
/// among the steps that keep one (0.47.0: the recovery words and a backup
/// key before a recovery key is confirmed).
#[test]
fn a_presence_proof_works_for_its_own_step_only() {
    use crate::vault_use_routes::BACKUP_RECIPIENT;
    let t = vault();
    let _p = Presence::approving();
    let tty = owner_tty();
    let key = k2_vault::agefmt::Identity::generate().recipient().encode();
    let add = format!("add:{key}");
    // password-set → recovery
    let tok = presence_token(&t, &tty, presence::PASSWORD_SET, None);
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &tty, json!({ "confirmToken": tok }));
    assert_presence_required(s, &v, "password-set → recovery");
    // backup key → recovery
    let tok = presence_token(&t, &tty, presence::BACKUP_KEY_ADD, Some(add.as_str()));
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &tty, json!({ "confirmToken": tok }));
    assert_presence_required(s, &v, "backup key → recovery");
    // recovery → backup key
    let tok = presence_token(&t, &tty, presence::RECOVERY_SETUP, None);
    let (s, v) = call(&t, BACKUP_RECIPIENT, &tty, json!({ "recipient": key, "confirmToken": tok }));
    assert_presence_required(s, &v, "recovery → backup key");
    // A step's proof doesn't reveal, and a reveal confirm doesn't set up.
    set_server(&t, "A", SENTINEL);
    let a_id = t.v.meta(&k2_vault::Selector::user(k2_vault::Scope::server(), "A"), &Actor::Owner).expect("meta").id;
    let tok = presence_token(&t, &owner(), presence::RECOVERY_SETUP, None);
    let (s, v) = call(&t, REVEAL, &owner(), json!({ "id": a_id, "confirmToken": tok }));
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    let tok = own_confirm(&t, &tty, "reveal", Some(a_id.as_str()));
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &tty, json!({ "confirmToken": tok }));
    assert_presence_required(s, &v, "a reveal confirm");
    // Nothing was set up along the way.
    assert_eq!(t.v.status().recovery, "unconfirmed");
    assert!(!t.v.status().holders.iter().any(|h| h.kind == "backup"));
}

#[test]
fn presence_steps_refuse_when_this_computer_has_no_check() {
    use crate::vault_use_routes::{BACKUP, BACKUP_RECIPIENT};
    let t = vault();
    let _p = Presence::offers(None, true);
    let out = TestDir::new("backup-none");
    let dir = std::fs::canonicalize(out.path()).expect("canon").display().to_string();
    for action in presence::VAULT_STEPS {
        let (s, v) = call(&t, CONFIRM_START, &owner_tty(), json!({ "action": action }));
        assert_eq!((s, code(&v)), (409, presence::CODE), "{action}: {v}");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("tell your owner") && !hint.contains("users add") && !hint.contains("--role owner"), "never tells an agent to make a login: {v}");
        let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": action, "secretId": dir, "method": presence::LOCAL_AUTH }));
        assert_eq!((s, code(&v)), (409, presence::CODE), "{action}: {v}");
    }
    // The steps that keep the check: refused, never let through on the
    // person check.
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &owner_tty(), json!({}));
    assert_eq!((s, code(&v)), (409, presence::CODE), "{v}");
    let key = k2_vault::agefmt::Identity::generate().recipient().encode();
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": key }));
    assert_eq!((s, code(&v)), (409, presence::CODE), "{v}");
    // 0.47.0: a backup takes no check at all.
    set_vault_password(&t, "correct horse battery");
    let (s, v) = call(&t, BACKUP, &owner_tty(), json!({ "destDir": dir }));
    assert_eq!(s, 200, "{v}");
    // The vault password doesn't stand in: refused as a method (0.47.0).
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": presence::RECOVERY_SETUP, "method": "vault-password", "password": "correct horse battery" }));
    assert_eq!((s, code(&v)), (400, "bad_method"), "{v}");
    assert_eq!(t.v.status().recovery, "unconfirmed");
    assert!(!t.v.status().holders.iter().any(|h| h.kind == "backup"));
}

#[test]
fn a_declined_presence_check_mints_nothing() {
    let t = vault();
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), false);
    let (s, v) = call(&t, CONFIRM_START, &owner_tty(), json!({ "action": presence::PASSWORD_SET }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["methods"], json!([presence::LOCAL_AUTH]), "only this computer's own check: {v}");
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": presence::PASSWORD_SET, "method": presence::LOCAL_AUTH }));
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    // Agents never reach it.
    let (s, v) = call(&t, CONFIRM_FINISH, &agent("ws1", true), json!({ "action": presence::PASSWORD_SET, "method": presence::LOCAL_AUTH }));
    assert_eq!((s, code(&v)), (403, "owner_only"), "{v}");
}

/// The K5 Admin Agent turn-on (the server switch `admin-agents`, one
/// agent's switch `admin-agent`, Kessel setup) is the one agent toggle
/// that still asks, on this computer's sheet (`presence`): an Owner login
/// with its own password; the owner token with Touch ID or Windows Hello,
/// or on a Linux server an owner login's password; never the vault
/// password; never an Admin or an agent. The lane registers the two
/// actions in `presence::ACTIONS`; this pins what the sheet gives them.
/// Bite: put `vault-password` back into `presence::methods`, or drop the
/// refusal at the top of `presence::finish`, and this fails.
#[test]
fn the_admin_agent_turn_on_takes_the_persons_own_password() {
    use k2_core::connect_users::{add_user, set_role, Role as R};
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    t.v.set_confirm_password("correct horse battery", &Actor::Owner).expect("vault password");
    for action in ["admin-agent", "admin-agents"] {
        // An Owner login: its own sign-in password.
        assert_eq!(presence::methods_for(&login(Role::Owner), action, Some("beta-on")), vec![presence::CONNECT_PASSWORD], "{action}");
        // The owner token on a Mac or Windows: that computer's own sheet.
        for os in [presence::LOCAL_AUTH, presence::WINDOWS_HELLO] {
            let _p = Presence::offers(Some(os), true);
            assert_eq!(presence::methods_for(&owner(), action, Some("beta-on")), vec![os], "{action} {os}");
        }
        // The owner token on a Linux server with an owner login: that
        // login's password (Create Kessel on Linux).
        let _p = Presence::offers(Some(presence::OWNER_LOGIN_PASSWORD), false);
        assert_eq!(presence::methods_for(&owner(), action, Some("beta-on")), vec![presence::OWNER_LOGIN_PASSWORD], "{action}");
        // Never the vault password, for anyone, with the shared refusal.
        for c in [owner(), owner_tty(), login(Role::Owner)] {
            assert!(!presence::methods_for(&c, action, Some("beta-on")).contains(&VAULT_PASSWORD_METHOD), "{action} as {c:?}");
            let e = presence::finish(&t.v, &c, action, Some("beta-on"), VAULT_PASSWORD_METHOD, None, Some("correct horse battery"), "test").unwrap_err();
            assert_eq!(e.code, "bad_method", "{action} as {c:?}: {}", e.hint);
            assert!(e.hint.contains("not the vault password"), "{}", e.hint);
        }
        // An Admin login, an agent and a shell tab: the owner's step.
        for c in [login(Role::Admin), agent("ws1", true), shell("ws1")] {
            assert!(presence::methods_for(&c, action, Some("beta-on")).is_empty(), "{action} as {c:?}");
            let e = presence::finish(&t.v, &c, action, Some("beta-on"), presence::CONNECT_PASSWORD, None, Some("x"), "test").unwrap_err();
            assert_eq!(e.code, "owner_only", "{action} as {c:?}: {}", e.hint);
        }
    }
    // The owner-login password the Linux owner token gives is that login's
    // own sign-in password: right one passes, a wrong one or none fails.
    add_user("rosa", "rosas sign-in pw").expect("rosa");
    set_role("rosa", R::Owner).expect("owner");
    presence::owner_login_check(&t.v, "admin-agents", None, "rosas sign-in pw").expect("the owner login's own password");
    assert_eq!(presence::owner_login_check(&t.v, "admin-agents", None, "correct horse battery").unwrap_err().code, "confirm_failed", "the vault password is not rosa's");
}

/// A Linux server: an owner login's sign-in password is the check; a
/// Connect login uses its own password.
#[test]
fn owner_login_password_is_the_check_on_a_linux_server() {
    use k2_core::connect_users::{add_user, set_role, Role as R};
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    let _p = Presence::offers(Some(presence::OWNER_LOGIN_PASSWORD), false);
    add_user("rosa", "rosas sign-in pw").expect("rosa");
    set_role("rosa", R::Owner).expect("owner");
    add_user("lee", "lees sign-in pw").expect("lee");
    set_role("lee", R::Owner).expect("owner 2");
    let (s, v) = call(&t, CONFIRM_START, &owner_tty(), json!({ "action": presence::PASSWORD_SET }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["methods"], json!([presence::OWNER_LOGIN_PASSWORD]), "{v}");
    assert_eq!(v["login"], Value::Null, "two owners: the CLI asks which: {v}");
    let finish = |user: Option<&str>, pw: &str| {
        let mut b = json!({ "action": presence::PASSWORD_SET, "method": presence::OWNER_LOGIN_PASSWORD, "password": pw });
        if let Some(u) = user {
            b["username"] = json!(u);
        }
        call(&t, CONFIRM_FINISH, &owner_tty(), b)
    };
    let (s, v) = finish(None, "rosas sign-in pw");
    assert_eq!((s, code(&v)), (400, "username_required"), "{v}");
    let (s, v) = finish(Some("rosa"), "wrong password!!");
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    let (s, v) = finish(Some("nobody"), "rosas sign-in pw");
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    let (s, v) = finish(Some("rosa"), "rosas sign-in pw");
    assert_eq!(s, 200, "{v}");
    let _ = v;
    // The vault setup form takes rosa's own password (lee's is not hers).
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner_tty(), json!({ "password": "correct horse battery", "ownerPassword": "rosas sign-in pw", "ownerLogin": "rosa" }));
    assert_eq!(s, 200, "{v}");
    // A Connect owner login confirms with its own password.
    let lee = VaultCaller { actor: Actor::Login { username: "lee".into(), role: Role::Owner }, channel: Channel::Login, session_id: None };
    let (s, v) = call(&t, CONFIRM_START, &lee, json!({ "action": presence::RECOVERY_SETUP }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["methods"], json!([presence::CONNECT_PASSWORD]), "{v}");
    let (s, v) = call(&t, CONFIRM_FINISH, &lee, json!({ "action": presence::RECOVERY_SETUP, "method": presence::CONNECT_PASSWORD, "password": "lees sign-in pw" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &lee, json!({ "confirmToken": v["token"] }));
    assert_eq!(s, 200, "{v}");
}

/// The steps outside the first setup keep their own confirms: changing a
/// set vault password, rotating a confirmed recovery key, and reveal.
#[test]
fn changing_a_set_password_and_rotating_a_confirmed_key_keep_their_confirms() {
    let t = vault();
    set_vault_password(&t, "correct horse battery");
    set_up_recovery(&t);
    // No presence check offered from here on: these don't need one.
    let _p = Presence::offers(None, false);
    // The person's own confirm (this computer's check, faked; 0.47.0).
    let _la = LocalAuth::approving();
    // An older client changing it with its confirm token still works.
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": "confirm-password-change", "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &owner_tty(), json!({ "password": "another horse battery", "confirmToken": v["token"] }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, RECOVERY_ROTATE, &owner_tty(), json!({}));
    assert_eq!((s, code(&v)), (403, "vault_confirm_required"), "{v}");
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": "recovery-rotate", "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, RECOVERY_ROTATE, &owner_tty(), json!({ "confirmToken": v["token"] }));
    assert_eq!(s, 200, "{v}");
    set_server(&t, "A", SENTINEL);
    let a_id = t.v.meta(&k2_vault::Selector::user(k2_vault::Scope::server(), "A"), &Actor::Owner).expect("meta").id;
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "reveal", "secretId": a_id, "method": "local-auth" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(&t, REVEAL, &owner(), json!({ "id": a_id, "confirmToken": v["token"] }));
    assert_eq!(s, 200, "reveal is unchanged: {v}");
}

// ── who can reach the checks, and what a token is bound to ──────────

/// Only the owner reaches these steps: an Admin login has a password of
/// its own, and is refused at the check and at each step, a token or not.
#[test]
fn an_admin_login_is_refused_at_every_presence_step() {
    use crate::vault_use_routes::{BACKUP, BACKUP_RECIPIENT};
    use k2_core::connect_users::{add_user, set_role, Role as R};
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    let _p = Presence::approving();
    add_user("lee", "lees sign-in pw").expect("lee");
    set_role("lee", R::Admin).expect("admin");
    let admin = login(Role::Admin);
    let out = TestDir::new("admin-steps");
    let dir = std::fs::canonicalize(out.path()).expect("canon").display().to_string();
    let key = k2_vault::agefmt::Identity::generate().recipient().encode();
    let steps: [(&str, Option<String>); 5] = [
        (presence::PASSWORD_SET, None),
        (presence::RECOVERY_SETUP, None),
        (presence::BACKUP_EXPORT_INITIAL, Some(dir.clone())),
        (presence::BOX_MOVE_EXPORT, Some("export:ab12cd".into())),
        (presence::BACKUP_KEY_ADD, Some(format!("add:{key}"))),
    ];
    for (action, sid) in &steps {
        let (s, v) = call(&t, CONFIRM_START, &admin, json!({ "action": action, "secretId": sid }));
        assert_eq!((s, code(&v)), (403, "owner_only"), "{action} start: {v}");
        let (s, v) = call(&t, CONFIRM_FINISH, &admin, json!({ "action": action, "secretId": sid, "method": presence::CONNECT_PASSWORD, "password": "lees sign-in pw" }));
        assert_eq!((s, code(&v)), (403, "owner_only"), "{action} finish with the right password: {v}");
    }
    // The steps themselves refuse an Admin login, even with a token minted
    // for it (the route's own owner check, not only the mint's).
    let mint = |action: &str, sid: Option<&str>| t.v.confirm.mint(action, sid, &admin.actor.stamp(), presence::CONNECT_PASSWORD);
    let (s, v) = call(&t, RECOVERY_SHOW_ONCE, &admin, json!({ "confirmToken": mint(presence::RECOVERY_SETUP, None) }));
    assert_eq!((s, code(&v)), (403, "owner_only"), "recovery words: {v}");
    assert!(v.get("phrase").is_none(), "{v}");
    let (s, v) = call(&t, BACKUP, &admin, json!({ "destDir": dir, "confirmToken": mint(presence::BACKUP_EXPORT_INITIAL, Some(&dir)) }));
    assert_eq!((s, code(&v)), (403, "owner_only"), "backup: {v}");
    let (s, v) = call(&t, BACKUP_RECIPIENT, &admin, json!({ "recipient": key, "confirmToken": mint(presence::BACKUP_KEY_ADD, Some(&format!("add:{key}"))) }));
    assert_eq!((s, code(&v)), (403, "owner_only"), "backup key: {v}");
    assert_eq!(t.v.status().recovery, "unconfirmed");
    assert!(!out.path().join("vault.db").exists());
    assert!(!t.v.status().holders.iter().any(|h| h.kind == "backup"));
    // 0.47.0: only an Owner sets up the vault.
    assert!(!t.v.has_confirm_password());
    let (s, v) = call(&t, CONFIRM_PASSWORD_SET, &admin, json!({ "password": "correct horse battery", "ownerPassword": "lees sign-in pw" }));
    assert_eq!((s, code(&v)), (403, "owner_only"), "an Admin login: {v}");
    assert!(!t.v.has_confirm_password());
}

/// A check made from one terminal is spent from that terminal only (its
/// Unix session), never from another one or over TCP. (0.47.0: on the
/// recovery words, a step that keeps the check.)
#[test]
fn a_presence_token_is_bound_to_the_terminal_that_asked() {
    use crate::vault::request_peer::{scoped, Peer};
    let t = vault();
    let _p = Presence::approving();
    let at = |bind: &str| Peer { bind: bind.into(), asker: Some("a terminal on this computer".into()) };
    let show = |tok: &str| call(&t, RECOVERY_SHOW_ONCE, &owner_tty(), json!({ "confirmToken": tok }));
    let tok = scoped(at("@sid:11"), || presence_token(&t, &owner_tty(), presence::RECOVERY_SETUP, None));
    let (s, v) = scoped(at("@sid:12"), || show(&tok));
    assert_presence_required(s, &v, "another terminal");
    assert!(v.get("phrase").is_none(), "{v}");
    let tok = scoped(at("@sid:11"), || presence_token(&t, &owner_tty(), presence::RECOVERY_SETUP, None));
    let (s, v) = show(&tok);
    assert_presence_required(s, &v, "over TCP");
    assert!(v.get("phrase").is_none(), "{v}");
    let tok = scoped(at("@sid:11"), || presence_token(&t, &owner_tty(), presence::RECOVERY_SETUP, None));
    let (s, v) = scoped(at("@sid:11"), || show(&tok));
    assert_eq!(s, 200, "the same terminal: {v}");
    assert!(v["phrase"].is_string(), "{v}");
}

/// The prompt names the step plainly, and who asks where K2 knows it.
#[test]
fn the_prompt_says_what_it_unlocks_and_who_asks() {
    use crate::vault::request_peer::{scoped, Peer};
    let t = vault();
    let _p = Presence::approving();
    let peer = Peer { bind: "@sid:21".into(), asker: Some("agent scout in a K2 terminal".into()) };
    scoped(peer, || {
        let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": presence::BOX_MOVE_EXPORT, "secretId": "export:ab12cd", "method": presence::LOCAL_AUTH }));
        assert_eq!(s, 200, "{v}");
    });
    assert_eq!(
        presence::fake::last_prompt().as_deref(),
        Some(format!("export your {} vault to another server (move key ab12cd) (asked from agent scout in a K2 terminal)", k2_core::brand::PRODUCT_NAME).as_str())
    );
    let _ = presence_token(&t, &owner(), presence::RECOVERY_SETUP, None);
    assert_eq!(presence::fake::last_prompt().as_deref(), Some(format!("show your {} vault recovery words", k2_core::brand::PRODUCT_NAME).as_str()));
}

/// The recovery words go only to a person's channel: never to a peer on
/// the vault socket that has no terminal, check or not.
#[test]
fn recovery_words_never_go_to_a_vault_socket_peer_without_a_terminal() {
    let t = vault();
    let _p = Presence::approving();
    let tok = presence_token(&t, &owner(), presence::RECOVERY_SETUP, None);
    let body = json!({ "confirmToken": tok }).to_string();
    let r = handle_on(&t.v, RECOVERY_SHOW_ONCE, Ok(owner()), body.as_bytes(), &HashMap::new(), crate::vault::human::SOCKET_NAME, None);
    assert!(r.status.starts_with("403") && r.body.contains("person_required"), "{}", r.body);
    assert!(!r.body.contains("phrase"), "{}", r.body);
    assert_eq!(t.v.status().recovery, "unconfirmed");
}

#[test]
fn backup_key_before_recovery_needs_presence() {
    use crate::vault_use_routes::{BACKUP_KEY_CONFIRM, BACKUP_RECIPIENT};
    let t = vault();
    let _p = Presence::approving();
    let key = k2_vault::agefmt::Identity::generate().recipient();
    let (age, fp) = (key.encode(), key.fingerprint());
    let has_backup = |t: &T| t.v.status().holders.iter().any(|h| h.kind == "backup");
    for c in [owner_tty(), owner()] {
        let (s, v) = call(&t, BACKUP_RECIPIENT, &c, json!({ "recipient": age }));
        assert_presence_required(s, &v, "no token");
    }
    // The person's own confirm for a backup key isn't this computer's check.
    let tok = own_confirm(&t, &owner_tty(), BACKUP_KEY_CONFIRM, Some(format!("add:{age}").as_str()));
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": age, "confirmToken": tok }));
    assert_presence_required(s, &v, "the person's own backup-key confirm");
    // And a check for another key doesn't add this one.
    let other = k2_vault::agefmt::Identity::generate().recipient().encode();
    let tok = presence_token(&t, &owner_tty(), presence::BACKUP_KEY_ADD, Some(&format!("add:{other}")));
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": age, "confirmToken": tok }));
    assert_presence_required(s, &v, "another key");
    assert!(!has_backup(&t));
    // With the check, bound to this key.
    let tok = presence_token(&t, &owner_tty(), presence::BACKUP_KEY_ADD, Some(&format!("add:{age}")));
    let (s, v) = call(&t, BACKUP_RECIPIENT, &owner_tty(), json!({ "recipient": age, "confirmToken": tok }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["fingerprint"], fp);
    assert!(has_backup(&t));
}

/// 0.47.0: making an Admin or an Owner and setting an owner
/// login's password with the owner token take no check, even where this
/// computer's check would decline; the role decides (each route's own
/// rules), and no agent or K2 terminal passport reaches the users routes.
/// An owner login's password is then the owner token's confirm on a
/// server with no check of its own. Bite: put a check back in
/// `presence::owner_login_change_on` → the set-role here answers 403.
#[test]
fn the_owner_token_makes_owner_logins_by_role_with_no_check() {
    use crate::connect_users_routes::{handle_add, handle_set_password_as, handle_set_role, SetPasswordActor};
    use k2_core::connect_users::{self as cu, Role as R};
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    let status = |r: &crate::cli_response::CliResponse| r.status[..3].parse::<u16>().expect("status");
    for path in ["/cli/users/add", "/cli/users/set-role", "/cli/users/set-password"] {
        assert!(!crate::session_token::is_agent_verb(path), "{path}");
    }
    // A check that would decline, were one asked.
    let _p = Presence::offers(Some(presence::LOCAL_AUTH), false);
    let r = handle_add(br#"{"username":"eve","password":"eves pw 12345","mustChangePassword":false}"#);
    assert_eq!(status(&r), 200, "{}", r.body);
    let r = handle_set_role(R::Owner, true, br#"{"username":"eve","role":"admin"}"#);
    assert_eq!(status(&r), 200, "making an Admin: {}", r.body);
    assert_eq!(cu::role_for_user("eve"), Some(R::Admin));
    let r = handle_set_role(R::Owner, true, br#"{"username":"eve","role":"owner"}"#);
    assert_eq!(status(&r), 200, "making an Owner: {}", r.body);
    assert_eq!(cu::role_for_user("eve"), Some(R::Owner));
    let r = handle_set_password_as(&SetPasswordActor::OwnerToken, br#"{"username":"eve","password":"a new pw 12345","mustChangePassword":false}"#);
    assert_eq!(status(&r), 200, "an owner login's password: {}", r.body);
    assert!(matches!(cu::check_and_record("eve", "a new pw 12345"), cu::LoginOutcome::Ok), "the new password works");
    // eve's password is now the owner token's confirm: the right one
    // mints, a wrong one and the vault password don't.
    let finish = |method: &str, pw: &str| call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": "rekey", "method": method, "password": pw }));
    let (s, v) = finish(presence::OWNER_LOGIN_PASSWORD, "not eves pw 12");
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    let (s, v) = finish("vault-password", "a new pw 12345");
    assert_eq!((s, code(&v)), (400, "bad_method"), "{v}");
    let (s, v) = finish(presence::OWNER_LOGIN_PASSWORD, "a new pw 12345");
    assert_eq!(s, 200, "{v}");
    assert!(v["token"].is_string(), "{v}");
}

/// 0.47.0: pairing a phone for the owner's own login and
/// turning Remote desktop on take no confirm: the role decides (each
/// route's own owner check), every time, with or without a token from an
/// older client. A token still mints only for a known step, and only with
/// an owner login's own password. Bite: put a check back in
/// `presence::owner_login_change_on` → the first change here fails.
#[test]
fn pairing_and_desktop_steps_take_no_confirm() {
    use k2_core::connect_users::{self as cu, Role as R};
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    cu::add_user("rosa", "rosas own pw 12").expect("rosa");
    cu::set_role("rosa", R::Owner).expect("owner");
    let _p = Presence::offers(Some(presence::OWNER_LOGIN_PASSWORD), false);
    for binding in ["pair:rosa", "pair:eve", "password:rosa", "desktop:console", "desktop:virtual"] {
        presence::owner_login_change_on(Some(&t.v), binding, None, "test").unwrap_or_else(|e| panic!("{binding}: {e:?}"));
        presence::owner_login_change_on(Some(&t.v), binding, Some("from-an-older-client"), "test").unwrap_or_else(|e| panic!("{binding} again: {e:?}"));
    }
    let (s, v) = call(
        &t,
        CONFIRM_FINISH,
        &owner_tty(),
        json!({ "action": presence::OWNER_LOGIN, "secretId": "pair:rosa", "method": presence::OWNER_LOGIN_PASSWORD, "password": "not rosas pw" }),
    );
    assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": presence::OWNER_LOGIN, "secretId": "desktop:other", "method": presence::OWNER_LOGIN_PASSWORD, "password": "rosas own pw 12" }));
    assert_eq!((s, code(&v)), (400, "bad_secret_id"), "{v}");
}

#[test]
fn ending_owner_chat_sessions_takes_a_confirm_bound_to_its_sid_or_all() {
    let t = vault();
    // The person's own confirm (this computer's check, faked; 0.47.0).
    let _la = LocalAuth::approving();
    let action = crate::chat_pass::handoff::END_CONFIRM_ACTION;
    assert_eq!(action, "chat-owner-sessions-end");
    assert!(CONFIRM_ACTIONS.contains(&action), "the action is on the confirm list");
    let finish = |secret: &str| -> String {
        let (s, v) = call(
            &t,
            CONFIRM_FINISH,
            &owner(),
            json!({ "action": action, "secretId": secret, "method": "local-auth" }),
        );
        assert_eq!(s, 200, "{secret}: {v}");
        v["token"].as_str().expect("token").to_string()
    };
    let stamp = Actor::Owner.stamp();
    let sid = "own_0123456789abcdef0123456789abcdef";
    // A confirm for one sid never ends another sid, nor every session.
    let tok = finish(sid);
    assert!(t.v.confirm.take(&tok, action, Some("own_ffffffffffffffffffffffffffffffff"), &stamp).is_err(), "bound to its sid");
    let tok = finish(sid);
    assert!(t.v.confirm.take(&tok, action, Some("all"), &stamp).is_err(), "a sid's confirm is not --all");
    let tok = finish(sid);
    assert!(t.v.confirm.take(&tok, "chat-owner-handoff", Some(sid), &stamp).is_err(), "bound to its action");
    let tok = finish(sid);
    match t.v.confirm.take(&tok, action, Some(sid), &stamp).expect("its own sid") {
        k2_vault::HumanProof::Confirmed { method } => assert_eq!(method, "local-auth"),
        k2_vault::HumanProof::None => panic!("a confirmed token is proof"),
    }
    assert!(t.v.confirm.take(&tok, action, Some(sid), &stamp).is_err(), "single use");
    // --all's confirm is its own binding.
    let tok = finish("all");
    assert!(t.v.confirm.take(&tok, action, Some(sid), &stamp).is_err(), "--all's confirm never ends one sid");
    let tok = finish("all");
    assert!(matches!(t.v.confirm.take(&tok, action, Some("all"), &stamp), Ok(k2_vault::HumanProof::Confirmed { .. })));
    // Agents never get one.
    let (s, v) = call(
        &t,
        CONFIRM_FINISH,
        &agent("ws1", true),
        json!({ "action": action, "secretId": "all", "method": "local-auth" }),
    );
    assert_eq!(s, 403, "{v}");
}

/// 0.46.18 field report: on a Linux server with no owner login and no
/// vault password, `k2 app uninstall --purge` and `k2 hostchat purge`
/// failed with `no_confirm_method` and no way forward. The Steward's
/// ruling: no terminal-outside-K2 shortcut. With no owner credential the
/// purge refuses and names the one command that sets an owner password
/// (an owner login, made with this computer's own check, which no agent
/// can pass); after that the owner token confirms the purge with that
/// login's password, every time.
#[test]
fn an_owner_purge_needs_an_owner_password_and_says_how_to_set_one() {
    let _home = crate::test_support::TempHome::new();
    let t = vault();
    let purge = |c: &VaultCaller, action: &str, method: &str, pw: &str| {
        call(&t, CONFIRM_FINISH, c, json!({ "action": action, "secretId": "shop", "method": method, "password": pw }))
    };
    if cfg!(target_os = "macos") {
        // A Mac has its own check (Touch ID) for the owner token.
        for &action in OWNER_PASSWORD_ACTIONS {
            let (s, v) = call(&t, CONFIRM_START, &owner_tty(), json!({ "action": action, "secretId": "shop" }));
            assert_eq!((s, v["methods"].clone()), (200, json!(["local-auth"])), "{action}: {v}");
        }
        return;
    }

    // 1. No owner credential at all: refused, naming the step. The old
    // terminal route is gone.
    for &action in OWNER_PASSWORD_ACTIONS {
        for c in [owner_tty(), owner()] {
            let (s, v) = call(&t, CONFIRM_START, &c, json!({ "action": action, "secretId": "shop" }));
            assert_eq!((s, code(&v)), (409, "no_confirm_method"), "{action}: {v}");
            let hint = v["error"]["hint"].as_str().expect("hint");
            assert!(hint.contains("no owner login yet"), "{hint}");
            assert!(hint.contains("users add <your-name> --role owner --keep-password"), "{hint}");
            assert!(hint.contains("tell your owner"), "{hint}");
            for method in ["terminal", presence::OWNER_LOGIN_PASSWORD] {
                let (s, v) = purge(&c, action, method, "whatever-it-is");
                assert_eq!((s, code(&v)), (400, "bad_method"), "{action} via {method}: {v}");
            }
        }
    }

    // 2. That step is a person's: no agent or K2 terminal passport reaches
    // the users routes, none may start the owner-login check, and the owner
    // token itself needs this computer's own check for it.
    for path in ["/cli/users/add", "/cli/users/set-role", "/cli/users/set-password"] {
        assert!(!crate::session_token::is_agent_verb(path), "{path}");
    }
    for c in [agent("ws1", true), shell("ws1")] {
        let (s, v) = call(&t, CONFIRM_START, &c, json!({ "action": presence::OWNER_LOGIN, "secretId": "role:olive" }));
        assert_eq!(s, 403, "{c:?}: {v}");
        let (s, v) = call(&t, CONFIRM_FINISH, &c, json!({ "action": presence::OWNER_LOGIN, "secretId": "role:olive", "method": presence::TERMINAL }));
        assert_eq!(s, 403, "{c:?}: {v}");
        assert!(v.get("token").is_none(), "{v}");
    }
    // 0.47.0: the owner token itself makes one by role (no check).
    presence::owner_login_change_on(Some(&t.v), "role:olive", None, "test").expect("the owner's role decides");

    // 3. The owner sets an owner password (an owner login): purge now asks
    // for it, and works with it, every time.
    k2_core::connect_users::add_user("olive", "olive-pass-123").expect("olive");
    k2_core::connect_users::set_role("olive", k2_core::connect_users::Role::Owner).expect("owner");
    for &action in OWNER_PASSWORD_ACTIONS {
        for c in [owner_tty(), owner()] {
            let (s, v) = call(&t, CONFIRM_START, &c, json!({ "action": action, "secretId": "shop" }));
            assert_eq!(
                (s, v["methods"].clone(), v["login"].clone(), v["ownerLogins"].clone()),
                (200, json!([presence::OWNER_LOGIN_PASSWORD]), json!("olive"), json!(1)),
                "{v}"
            );
            let (s, v) = purge(&c, action, presence::OWNER_LOGIN_PASSWORD, "not-the-password");
            assert_eq!((s, code(&v)), (403, "confirm_failed"), "{v}");
            let (s, v) = purge(&c, action, presence::OWNER_LOGIN_PASSWORD, "olive-pass-123");
            assert_eq!(s, 200, "{action}: {v}");
            let tok = v["token"].as_str().expect("token").to_string();
            assert!(t.v.confirm.take(&tok, action, Some("other"), "owner").is_err(), "bound to the App");
            for _ in 0..2 {
                let (s, v) = purge(&c, action, presence::OWNER_LOGIN_PASSWORD, "olive-pass-123");
                assert_eq!(s, 200, "every time: {v}");
                let tok = v["token"].as_str().expect("token").to_string();
                let proof = t.v.confirm.take(&tok, action, Some("shop"), "owner").expect("the owner's purge of shop");
                assert!(matches!(&proof, k2_vault::HumanProof::Confirmed { method } if method == presence::OWNER_LOGIN_PASSWORD), "{proof:?}");
                assert!(t.v.confirm.take(&tok, action, Some("shop"), "owner").is_err(), "single use");
            }
        }
        // A Connect login confirms with its own password, never another's;
        // agents get nothing.
        let (s, v) = call(&t, CONFIRM_START, &login(Role::Owner), json!({ "action": action, "secretId": "shop" }));
        assert_eq!((s, v["methods"].clone()), (200, json!(["connect-password"])), "{v}");
        let (s, v) = purge(&login(Role::Owner), action, presence::OWNER_LOGIN_PASSWORD, "olive-pass-123");
        assert_eq!((s, code(&v)), (400, "bad_method"), "{v}");
        for c in [agent("ws1", true), shell("ws1")] {
            let (s, v) = purge(&c, action, presence::OWNER_LOGIN_PASSWORD, "olive-pass-123");
            assert_eq!(s, 403, "{c:?}: {v}");
            assert!(v.get("token").is_none(), "{v}");
        }
    }
    // 0.47.0: an owner login's password confirms any step for the owner
    // token, not only the purges.
    let (s, v) = call(&t, CONFIRM_FINISH, &owner_tty(), json!({ "action": "rekey", "method": presence::OWNER_LOGIN_PASSWORD, "password": "olive-pass-123" }));
    assert_eq!(s, 200, "{v}");
    assert!(v["token"].is_string(), "{v}");

    // 4. A vault password changes nothing: the owner login's password still
    // confirms, and the vault password never does.
    set_vault_password(&t, "correct horse battery");
    let (s, v) = call(&t, CONFIRM_START, &owner_tty(), json!({ "action": "app-purge", "secretId": "shop" }));
    assert_eq!((s, v["methods"].clone()), (200, json!([presence::OWNER_LOGIN_PASSWORD])), "{v}");
    let (s, v) = purge(&owner_tty(), "app-purge", "vault-password", "correct horse battery");
    assert_eq!((s, code(&v)), (400, "bad_method"), "{v}");
    let (s, v) = purge(&owner_tty(), "app-purge", presence::OWNER_LOGIN_PASSWORD, "olive-pass-123");
    assert_eq!(s, 200, "{v}");
}

/// What the local-auth fake was asked last (a fn pointer can't capture).
static SHEET_SEEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// K2 Design: macOS shows a person check as "<app> is trying to <text>",
/// so every vault confirm's text is a verb phrase that names the vault.
/// Every action is worded once: by a builder of its own, or by a row of
/// CONFIRM_WORDS when `bound_step` falls through to it (each row's action
/// really does); every row, and presence's own words, start with a verb;
/// and the sheet frames them as "use your <product> vault to <words>".
#[test]
fn every_vault_confirm_reads_as_a_verb_phrase_on_the_sheet() {
    // The verbs the words start with (rows, presence, builders).
    const VERBS: &[&str] = &[
        "accept", "add", "approve", "bind", "change", "choose", "copy", "delete", "end", "export", "finish", "give",
        "hand", "let", "lock", "loosen", "make", "move", "open", "pair", "put", "re-key", "re-place", "remove",
        "replace", "require", "restore", "resume", "reveal", "roll", "rotate", "run", "seal", "send", "set", "share",
        "show", "store", "suspend", "switch", "take", "turn", "use", "widen", "wipe", "write",
    ];
    let verb_first = |s: &str| VERBS.contains(&s.split(' ').next().unwrap_or(""));
    // The actions whose words come from a builder (bound_step's other
    // branches, presence::reason, the phone card's original action).
    let built: &[&str] = &[
        crate::permission::actions::vault::SHARE_CONFIRM,
        crate::permission::actions::chat_cards::KEY_CONFIRM,
        crate::permission::actions::chat_cards::GOV_CONFIRM,
        crate::permission::actions::recording::CONFIRM,
        crate::apps::recording_routes::CONFIRM_WIDEN,
        crate::apps::recording_routes::CONFIRM_OWNER,
        crate::permission::actions::voice_recording::START_CONFIRM,
        crate::permission::actions::voice_recording::DM_CONFIRM,
        presence::RECOVERY_SETUP,
        presence::PASSWORD_SET,
        presence::BACKUP_EXPORT_INITIAL,
        presence::BOX_MOVE_EXPORT,
        presence::BACKUP_KEY_ADD,
        presence::OWNER_LOGIN,
        presence::ISOLATION_LAYOUT,
        crate::vault_use_routes::BACKUP_KEY_CONFIRM,
        crate::vault_use_routes::BACKUP_EXPORT_CONFIRM,
        crate::vault_use_routes::CARRY_EXPORT_CONFIRM,
        k2_core::compute::trust::CONFIRM_TRUST,
        k2_core::compute::trust::CONFIRM_SIGNER,
        crate::app_push::creds::CONFIRM_ACTION,
        crate::app_push::CONFIRM_ON,
        crate::app_pairing::CONFIRM_ACTION,
        crate::apps::chat_key_routes::CONFIRM_ACTION,
        crate::clone_vault::CONFIRM_ACTION,
        crate::vault_systemd_routes::CONFIRM_ACTION,
        crate::email_notify::CONFIRM_SENDER,
        crate::email_notify::CONFIRM_SYSTEM_SENDER,
        crate::email_notify::CONFIRM_RELAY,
        crate::email_notify::CONFIRM_TEST,
        crate::email_notify::CONFIRM_APP_ON,
        crate::email_notify::CONFIRM_APP_ANY,
        crate::email_notify::CONFIRM_RESUME,
        crate::email_notify::CONFIRM_AGENT_ON,
        phone::CARD_CONFIRM,
        crate::compliance_routes::PURGE_CONFIRM_ACTION,
        // Turning an agent's permissions on, and enrolling a phone's approver
        // keys: the agent and switches, or the phone and login, from the
        // server's records (agent_access::presence::confirm_reason; its words
        // are pinned in agent_access::presence_tests).
        crate::agent_access::presence::CONFIRM_ACTION,
        crate::agent_access::keys::ENROL_CONFIRM,
        // The kernel checks' switch: presence's own step (presence::reason).
        presence::KERNEL_CHECKS,
        // "Agents can use sudo without a password" (presence::reason).
        presence::AGENTS_NOPASSWD,
    ];
    let worded = |a: &str| CONFIRM_WORDS.iter().filter(|(w, _)| *w == a).count();
    for (a, words) in CONFIRM_WORDS {
        assert_eq!(worded(a), 1, "{a}: one row");
        assert!(CONFIRM_ACTIONS.contains(a), "{a}: a row for a confirm action");
        assert!(!built.contains(a), "{a}: a row and a builder");
        assert!(verb_first(words), "{a}: {words:?} starts with a verb");
        assert!(!words.ends_with('.') && !words.chars().next().is_some_and(char::is_uppercase), "{a}: {words:?}");
    }
    let t = vault();
    for a in CONFIRM_ACTIONS {
        assert_eq!(CONFIRM_ACTIONS.iter().filter(|x| *x == a).count(), 1, "{a}: listed once");
        assert!(built.contains(a) != (worded(a) == 1), "{a}: worded by a builder or by CONFIRM_WORDS, exactly one");
        if worded(a) == 1 {
            // No builder answers it: bound_step falls through to the row.
            let (sid, text) = bound_step(&t.v, &owner(), a, &ConfirmBody::default()).unwrap_or_else(|e| panic!("{a}: {}", e.code));
            assert_eq!((sid, text.as_str()), (None, confirm_words(a)), "{a}");
            let b = ConfirmBody { label: Some("  the\nimport ".into()), ..Default::default() };
            let (_, text) = bound_step(&t.v, &owner(), a, &b).unwrap_or_else(|e| panic!("{a}: {}", e.code));
            assert_eq!(text, format!("{} (theimport)", confirm_words(a)), "{a}: the label in brackets, no control characters");
        }
    }
    // presence's own steps, every shape.
    let r = k2_vault::agefmt::Identity::generate().recipient();
    for (a, s) in [
        (presence::PASSWORD_SET, None),
        (presence::RECOVERY_SETUP, None),
        (presence::BACKUP_EXPORT_INITIAL, Some("/tmp/bk".to_string())),
        (presence::BACKUP_EXPORT_INITIAL, None),
        (presence::BOX_MOVE_EXPORT, Some("export:ab12".to_string())),
        (presence::BOX_MOVE_EXPORT, None),
        (presence::BACKUP_KEY_ADD, Some(format!("add:{}", r.encode()))),
        (presence::BACKUP_KEY_ADD, None),
        (presence::ISOLATION_LAYOUT, None),
        (presence::OWNER_LOGIN, Some("role:eve".to_string())),
        (presence::OWNER_LOGIN, Some("password:eve".to_string())),
        (presence::OWNER_LOGIN, Some("principal:ws1".to_string())),
        (presence::OWNER_LOGIN, Some("compliance-setting:enabled=false".to_string())),
        (presence::OWNER_LOGIN, None),
    ] {
        let words = presence::reason(a, s.as_deref());
        assert!(verb_first(&words), "{a}: {words:?} starts with a verb");
        // The prompt is the step's words; an owner-login step with no known
        // asker keeps the owner-key warning after them, whole (0.46.20).
        let want = if a == presence::OWNER_LOGIN { format!("{words}{}", presence::ASKED_BY_OWNER_KEY) } else { words.clone() };
        assert_eq!(presence::prompt(a, s.as_deref()), want, "{a}: the prompt is the step's words");
        if a != presence::OWNER_LOGIN && a != presence::ISOLATION_LAYOUT {
            assert!(words.contains(&format!("{PRODUCT_NAME} vault")), "{a}: names the vault: {words:?}");
        }
    }
    // The sheet's frame.
    let pn = PRODUCT_NAME;
    assert_eq!(sheet_text("reveal a secret (OPENAI_KEY)"), format!("use your {pn} vault to reveal a secret (OPENAI_KEY)"));
    assert_eq!(sheet_text("Give App x a chat key"), format!("use your {pn} vault to give App x a chat key"), "a capitalised verb in lower case");
    assert_eq!(sheet_text("SMTP relay"), format!("use your {pn} vault to SMTP relay"), "an all-caps word is left alone");
    assert_eq!(sheet_text(" rotate\nthe\u{1b}key "), format!("use your {pn} vault to rotatethekey"));
    let long = format!("reveal {}", "x".repeat(400));
    assert_eq!(sheet_text(&long), format!("use your {pn} vault to {}", &long[..160]), "at most 160 characters of words");
    for (a, words) in CONFIRM_WORDS {
        assert_eq!(sheet_text(words), format!("use your {pn} vault to {words}"), "{a}");
    }
    // End to end: the text this computer's check is given.
    test_hooks::set_local_auth_fake(Some(|r| {
        *SHEET_SEEN.lock().expect("seen") = Some(r.to_string());
        Ok(())
    }));
    let (s, v) = call(&t, CONFIRM_FINISH, &owner(), json!({ "action": "reveal", "method": "local-auth", "label": "OPENAI_KEY" }));
    test_hooks::set_local_auth_fake(None);
    assert_eq!(s, 200, "{v}");
    assert_eq!(SHEET_SEEN.lock().expect("seen").as_deref(), Some(format!("use your {pn} vault to reveal a secret (OPENAI_KEY)").as_str()));
}

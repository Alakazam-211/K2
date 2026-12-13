//! The Steward's checks on the generic card (12-08): every K and N row of
//! the owner-card verb list, and every route whose answer carries secret
//! material, is answered by the never-list, a specific wall row or a
//! machine hint. None falls through to `request.once`.

use std::collections::HashMap;

use k2_core::db::schema::WorkspaceSession;
use serde_json::{json, Value};

use super::super::actions::request_once;
use super::super::walls::{self, Refused};
use super::never_for;

struct Ws {
    id: String,
    handle: String,
}

fn seed(tag: &str) -> Ws {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, format!("/tmp/pc-genv-{handle}")],
    )
    .expect("seed project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    Ws { id, handle }
}

fn owner_only() -> Value {
    json!({"ok": false, "error": {"code": "owner_only", "hint": "x"}})
}

/// How a verb-list row is probed.
enum Probe {
    /// A refused request: status, method, path, JSON body (`""` for none;
    /// `{other}` is another workspace's handle) and the refusal's code.
    Req(u16, &'static str, &'static str, &'static str, &'static str),
    /// A catalog row that is never a card (no route of its own).
    NotCardable(&'static str),
    /// The text an agent gets while its cards are off (no route).
    CardsOff,
}

/// Every row of `.k2/prds/owner-card-verbs-0471.md` (rev 2, the Steward's
/// 12-07 ruling) in bucket K or N: §5's K, N and N/C tables and §4's K and
/// N rows. Kept in step with that list by `scripts/permission/verb-list-check.sh
/// <the md>`, which fails when an id is on one side only. A row with several
/// routes has a probe for each.
const VERB_LIST_K_N: &[(&str, Probe)] = &[
    // §5 K.
    ("C-125", Probe::Req(403, "POST", "/cli/root-helper/update", "", "owner_only")),
    ("C-125", Probe::Req(403, "POST", "/cli/root-helper/rollback", "", "owner_only")),
    // §5 N/C (the roster key half).
    ("C-174", Probe::Req(403, "GET", "/cli/compute/roster/key", "", "forbidden")),
    // §5 N.
    ("C-35", Probe::Req(403, "POST", "/cli/compute/run", r#"{"workspace":"{other}"}"#, "forbidden")),
    ("C-65", Probe::Req(403, "POST", "/cli/compute/nodes/admin", r#"{"node":"rig4"}"#, "remote_admin_off")),
    ("C-67", Probe::Req(403, "POST", "/cli/compute/nodes/enroll-code", "", "owner_only")),
    ("C-72", Probe::Req(403, "POST", "/cli/compute/run", "", "package_denied")),
    ("C-80", Probe::Req(403, "POST", "/cli/desktop/env", "", "not_your_desktop")),
    ("C-80", Probe::Req(403, "POST", "/cli/desktop/env", "", "desktop_in_use")),
    ("C-83", Probe::Req(403, "POST", "/cli/vault/backup/recipient", "", "owner_only")),
    ("C-89", Probe::Req(403, "POST", "/cli/zen/garden/lock", r#"{"garden":"garden-2","locked":false}"#, "owner_only")),
    ("C-90", Probe::NotCardable("garden.guests")),
    ("C-95", Probe::Req(403, "POST", "/cli/auth/device/pair-code", "", "owner_only")),
    ("C-95", Probe::Req(403, "GET", "/cli/auth/devices", "", "owner_only")),
    ("C-103", Probe::Req(403, "POST", "/cli/remote-session/grant", "", "owner_only")),
    ("C-103", Probe::Req(403, "POST", "/cli/remote-session/shell/spawn", "", "owner_only")),
    ("C-108", Probe::Req(403, "POST", "/cli/daemon/hook-revoke-all", "", "owner_only")),
    ("C-117", Probe::Req(403, "GET", "/cli/notify/prefs", "", "owner_only")),
    ("C-117", Probe::Req(403, "POST", "/cli/people/name", "", "owner_only")),
    ("C-151", Probe::Req(403, "POST", "/cli/clone-proposal/approve", "", "person_only")),
    ("C-152", Probe::Req(403, "POST", "/cli/approve/answer", "", "owner_only")),
    ("C-152", Probe::Req(403, "POST", "/cli/approve/keys/add", "", "owner_only")),
    ("C-154", Probe::Req(403, "GET", "/cli/permission/pending", "", "forbidden")),
    ("C-163", Probe::Req(403, "POST", "/cli/feedback/answer", "", "owner_only")),
    ("C-169", Probe::Req(403, "POST", "/cli/agents/build-launch", "", "owner_only")),
    ("C-175", Probe::Req(403, "POST", "/cli/ci/signer/reveal", "", "person_only")),
    ("C-178", Probe::Req(403, "POST", "/cli/compute/trust/withdraw", "", "forbidden")),
    ("C-184", Probe::Req(403, "POST", "/cli/compute/run", "", "userns_owner_only")),
    ("C-185", Probe::Req(403, "POST", "/cli/compute/run", "", "fenced_no_source")),
    ("C-185", Probe::Req(403, "POST", "/cli/ci/run", "", "fenced_agent_git")),
    ("C-187", Probe::Req(403, "POST", "/cli/compute/nodes/packages/policy", "", "not_node_owner")),
    ("C-189", Probe::Req(409, "POST", "/cli/compute/nodes/packages/request", "", "requests_unsupported")),
    ("C-191", Probe::Req(409, "POST", "/cli/compute/run", "", "no_package_mapping")),
    ("C-208", Probe::Req(403, "POST", "/cli/app/remote-pass/rotate", "", "owner_only")),
    ("C-209", Probe::Req(403, "POST", "/cli/app/key/mint", r#"{"app":"jobs","deliver":"show"}"#, "owner_only")),
    ("C-217", Probe::Req(403, "POST", "/cli/app/db/connect", "", "cluster_not_yours")),
    ("C-218", Probe::Req(403, "POST", "/cli/app/box-service", "", "box_service_refused")),
    ("C-220", Probe::Req(403, "POST", "/cli/app/handover/accept", "", "owner_only")),
    ("C-227", Probe::Req(403, "GET", "/cli/skin/me", "", "pass_required")),
    ("C-232", Probe::Req(403, "POST", "/cli/publish/open", "", "approver_lost_access")),
    ("C-242", Probe::Req(403, "POST", "/cli/mail/profile", "", "owner_only")),
    ("C-243", Probe::Req(403, "POST", "/cli/mail/self/forward/add", "", "owner_only")),
    ("C-249", Probe::Req(403, "POST", "/cli/home-chat/dm", "", "agents_use_k2_chat")),
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    ("C-251", Probe::Req(403, "POST", "/cli/k5-handover/arm", "", "owner_only")),
    ("C-258", Probe::Req(403, "POST", "/cli/postal/code", "", "postal_people_only")),
    ("C-261", Probe::Req(403, "GET", "/cli/sew/app/channels", "", "app_pass_required")),
    ("C-262", Probe::Req(403, "POST", "/cli/sew/pass", "", "owner_only")),
    ("C-268", Probe::Req(403, "POST", "/cli/sew/server/recovery-key", "", "owner_only")),
    ("C-277", Probe::Req(403, "POST", "/cli/sew/approvals/approve", "", "approvals_people_only")),
    ("C-277", Probe::Req(403, "POST", "/cli/sew/chat/edit", "", "not_author")),
    ("C-280", Probe::Req(403, "POST", "/cli/vault/confirm/start", "", "owner_only")),
    ("C-281", Probe::Req(403, "POST", "/cli/vault/reveal", r#"{"name":"PIN"}"#, "owner_only")),
    ("C-282", Probe::Req(403, "POST", "/cli/vault/recovery/rotate", "", "owner_only")),
    ("C-285", Probe::Req(403, "POST", "/cli/vault/restore", "", "owner_only")),
    ("C-291", Probe::Req(403, "POST", "/cli/voice/join", "", "agents_not_in_voice")),
    ("C-294", Probe::Req(403, "GET", "/cli/zen/blob/get", "", "owner_only")),
    ("C-303", Probe::Req(403, "GET", "/cli/zen/lib/fetch", "", "owner_only")),
    ("C-310", Probe::CardsOff),
    ("C-322", Probe::Req(403, "POST", "/cli/ci/signer/add", "", "person_only")),
    ("C-323", Probe::Req(403, "GET", "/cli/compute/roster/key", "", "forbidden")),
    ("C-326", Probe::Req(403, "POST", "/cli/sew/server/recovery-key", "", "owner_only")),
    ("C-331", Probe::Req(403, "POST", "/cli/llm/accounts/add-key", "", "owner_only")),
    ("C-336", Probe::Req(403, "POST", "/cli/app/remote-pass/rotate", "", "owner_only")),
    ("C-347", Probe::Req(403, "POST", "/cli/vault/confirm-password/set", "", "owner_only")),
    ("C-349", Probe::Req(403, "POST", "/cli/vault/send", r#"{"to":"atlas::box","valueB64":"aGVsbG8="}"#, "owner_only")),
    ("C-350", Probe::Req(403, "POST", "/cli/root-helper/update", "", "owner_only")),
    ("C-350", Probe::Req(403, "POST", "/cli/app/box/prepare", r#"{"installPodman":true}"#, "owner_only")),
    // §4 K and N.
    ("OW-2c-4", Probe::Req(403, "POST", "/cli/agent-isolation/kernel", r#"{"op":"off"}"#, "owner_only")),
    ("OW-2c-4", Probe::Req(403, "POST", "/cli/agent-isolation/layout", r#"{"mode":"off"}"#, "owner_only")),
    ("OW-2c-9", Probe::Req(403, "POST", "/cli/git/notes/add", "", "owner_only")),
    ("TC-1", Probe::Req(403, "POST", "/cli/sudo/run", "", "no_root_fenced")),
    ("TC-2", Probe::Req(403, "POST", "/cli/sudo/run", "", "cwd_in_fenced_workspace")),
    ("TC-3", Probe::Req(403, "POST", "/cli/sudo/run", "", "sudo_not_cardable")),
    ("ISO-1", Probe::Req(403, "POST", "/cli/fs/read", "", "path_out_of_reach")),
    ("VU-2", Probe::Req(403, "POST", "/cli/vault/backup/recipient", "", "owner_only")),
    ("GC-1", Probe::CardsOff),
    // §4 K (0.47.2, fed-peer-revoke): unblocking a server is never a card
    // (it trusts a server's key again without a pairing).
    ("FP-3", Probe::Req(403, "POST", "/cli/federation/peers/unblock", r#"{"peer":"atlas.k2.dev"}"#, "owner_only")),
    ("FP-3", Probe::NotCardable("federation.peer-unblock")),
];

/// A refusal of `ws`'s on the wire, and whether the never-list, a wall row
/// or a machine hint answers it (anything but the generic card).
fn probe_req(ws: &Ws, other: &Ws, status: u16, method: &str, path: &str, body: &str, code: &str) -> (Option<Value>, bool) {
    let params: HashMap<String, String> = HashMap::new();
    let body: Option<Value> = (!body.is_empty())
        .then(|| serde_json::from_str(&body.replace("{other}", &other.handle)).unwrap_or_else(|e| panic!("{path}: probe body: {e}")));
    let response = json!({"ok": false, "error": {"code": code, "hint": "x"}});
    let req = Refused { status, method, path, params: &params, body: body.as_ref(), response: &response, workspace_id: &ws.id };
    let covered = never_for(&req).is_some()
        || walls::find_row(&req).is_some()
        || walls::MACHINE_HINTS.iter().any(|(c, _)| *c == code)
        || !matches!(status, 401 | 403);
    (walls::permission_on_wire(&req), covered)
}

/// Every K and N row of the Steward's verb list is answered by the
/// never-list, a specific wall row or a machine hint: none falls through to
/// request.once. Bite: delete one N row's never-list entry and this is red.
#[test]
fn generic_card_verb_list_k_and_n_rows_never_reach_request_once() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gvl");
    let other = seed("gvo");
    let mut ids: Vec<&str> = VERB_LIST_K_N.iter().map(|(id, _)| *id).collect();
    ids.sort_unstable();
    ids.dedup();
    // 56 N rows, the N/C roster key, C-125 (K) and §4's 9 K and N rows
    // (FP-3 since 0.47.2).
    assert_eq!(ids.len(), 67, "{ids:?}");
    for (id, probe) in VERB_LIST_K_N {
        match probe {
            Probe::Req(status, method, path, body, code) => {
                let (p, covered) = probe_req(&ws, &other, *status, method, path, body, code);
                assert!(covered, "{id} {method} {path} ({code}): nothing but the generic card answers it");
                if let Some(p) = p {
                    assert_ne!(p["action"], request_once::ACTION, "{id} {method} {path} ({code}) fell through to request.once: {p}");
                }
            }
            Probe::NotCardable(action) => {
                let n = crate::permission::present::find_not_cardable(action).unwrap_or_else(|| panic!("{id}: {action} is no not-cardable row"));
                assert!(matches!(n.why, k2_core::permission::catalog::NotCardable::Never { .. }), "{id}: {action}: {:?}", n.why);
            }
            Probe::CardsOff => {
                // Cards off for the agent (the tiers off): no card line at
                // all, generic or otherwise.
                let _cards = k2_core::test_env::EnvVar::set(k2_core::permission::ENV_FORCE_ON, "1");
                k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, false).expect("cards off");
                let out = walls::teach("403 Forbidden", "POST", "/cli/agent-templates/add", &HashMap::new(), None, &ws.id, &owner_only().to_string());
                assert!(out.is_none(), "{id}: cards off taught {out:?}");
            }
        }
    }
}

/// Every route whose answer carries secret material is on the never-list
/// or has its own card; redacting the answer is only the backstop. Bite:
/// take one such route off the never-list and this is red.
#[test]
fn generic_card_secret_returning_routes_are_never_or_their_own_card() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gsr");
    // Routes with a card of their own (the secret goes to the approver only).
    const OWN_CARD: &[&str] = &["/cli/skin/users/reset-link"];
    const SECRET_ROUTES: &[(&str, &str, &str)] = &[
        ("POST", "/cli/vault/reveal", r#"{"name":"PIN"}"#),
        ("POST", "/cli/vault/fetch", r#"{"name":"PIN"}"#),
        ("POST", "/cli/vault/get", r#"{"name":"PIN"}"#),
        ("POST", "/cli/vault/file", r#"{"name":"PIN"}"#),
        ("POST", "/cli/vault/env-file", ""),
        ("POST", "/cli/vault/run", ""),
        ("POST", "/cli/vault/systemd-cred", ""),
        ("POST", "/cli/vault/carry/export", ""),
        ("POST", "/cli/vault/recovery/show-once", ""),
        ("POST", "/cli/clone/vault/export", ""),
        ("POST", "/cli/migrate/secrets/export", ""),
        ("POST", "/cli/api-keys/create", r#"{"label":"ci"}"#),
        ("POST", "/cli/app/key/mint", r#"{"app":"jobs","deliver":"show"}"#),
        ("POST", "/cli/app/remote-pass/rotate", r#"{"app":"jobs"}"#),
        ("GET", "/cli/app/updates/token", ""),
        ("POST", "/cli/skin-tokens", ""),
        ("POST", "/cli/skin/identity-token", ""),
        ("POST", "/cli/sew/pass", ""),
        ("POST", "/cli/remote-session/grant", ""),
        ("POST", "/cli/auth/device/pair-code", ""),
        ("POST", "/cli/auth/password/link", ""),
        ("POST", "/cli/fs/download/token", ""),
        ("POST", "/cli/fs/upload/token", ""),
        ("POST", "/cli/thread/attachment/token", ""),
        ("POST", "/cli/users/reset-link", r#"{"username":"dana"}"#),
        ("POST", "/cli/skin/users/reset-link", r#"{"user":"dana"}"#),
        ("GET", "/cli/compute/roster/key", ""),
        ("GET", "/cli/compute/admin/approval-key", ""),
        ("GET", "/cli/sew/keys", ""),
        ("POST", "/cli/sew/server/recovery-key", ""),
        ("POST", "/cli/app/push/credentials", ""),
        ("GET", "/cli/app/link", ""),
        ("POST", "/cli/app/link/rotate", ""),
        ("GET", "/cli/app/pairing", ""),
        ("POST", "/cli/mail/app-password", ""),
        ("POST", "/cli/mail/address/password", ""),
        ("POST", "/cli/mail/profile", ""),
        ("POST", "/cli/ci/signer/reveal", ""),
        ("POST", "/cli/federation/pair/v2/reveal", ""),
        ("POST", "/cli/app/test-guest/password", ""),
        ("POST", "/cli/llm/accounts/add-key", ""),
    ];
    let params: HashMap<String, String> = HashMap::new();
    for (method, path, body) in SECRET_ROUTES {
        let body: Option<Value> = (!body.is_empty()).then(|| serde_json::from_str(body).expect("probe body"));
        let response = owner_only();
        let req = Refused { status: 403, method, path, params: &params, body: body.as_ref(), response: &response, workspace_id: &ws.id };
        if OWN_CARD.contains(path) {
            assert!(walls::find_row(&req).is_some(), "{method} {path}: its own card is gone");
        } else {
            assert!(never_for(&req).is_some(), "{method} {path} hands back secret material and is not on the never-list");
        }
        let p = walls::permission_on_wire(&req).unwrap_or_else(|| panic!("{path}: a 403 always says what to do"));
        assert_ne!(p["action"], request_once::ACTION, "{method} {path} reached request.once: {p}");
    }
}

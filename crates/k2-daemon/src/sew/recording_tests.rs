//! `k2 hostchat recording` (0.46.11 K-a) over a fake box: the gates
//! (`sew_feature_missing` until Sew reports `app_recording`, a protocol-15
//! helper), who may enable (an Owner or Admin in person; an agent gets
//! `person_only` and the card), the preflight's named fixes, the hard model
//! check, and the two switches (disable keeps everything, uninstall keeps
//! recordings).

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use k2_core::connect_users::Role;
use serde_json::{json, Value};

use super::*;
use crate::sew::ops::fake::{helper_ok, FakeOps, GIB, INSTALL_ID};
use crate::sew::routes::{handle_env, Who};
use crate::sew::secrets::MemSecrets;
use k2_core::brand::CLI_NAME;

const TARBALL: &str = "/home/k2/sew.tar.gz";
const REC: &str = "/home/k2/sew-recorder.tar.gz";
const TRA: &str = "/home/k2/sew-transcriber.tar.gz";
const MODEL: &str = "/home/k2/sew-asr-test-q8_0.gguf";
/// The model's licence file, beside it (as Sew publishes them).
const MODEL_LICENCE: &str = "/home/k2/sew-asr-test-LICENSE.txt";

fn fixture(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-root-proto/testdata/sew").join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

struct T {
    env: Env<'static>,
    ops: &'static FakeOps,
    _db: k2_core::db::TestDbGuard,
}

fn bare() -> T {
    let ops: &'static FakeOps = Box::leak(Box::new(FakeOps::new()));
    {
        let mut f = ops.files.lock().unwrap();
        f.insert(TARBALL.into(), fixture("sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
        f.insert(REC.into(), fixture("sew-recorder-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
        f.insert(TRA.into(), fixture("sew-transcriber-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
        f.insert(MODEL.into(), fixture("sew-asr-test-q8_0.gguf"));
        f.insert(MODEL_LICENCE.into(), fixture("sew-asr-test-LICENSE.txt"));
    }
    let env = Env {
        ops,
        secrets: Box::leak(Box::new(MemSecrets::default())),
        latch: Box::leak(Box::new(AtomicBool::new(false))),
        token: Box::leak(Box::new(Mutex::new(None))),
    };
    let db = k2_core::db::scoped_for_test();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (id, on) in [("w-it", 1), ("w-plain", 0)] {
            conn.execute(
                "INSERT INTO projects (id, name, path, handle, agents_can_manage_chat) VALUES (?1, ?1, ?2, ?1, ?3)",
                rusqlite::params![id, format!("/t/{id}"), on],
            )
            .unwrap();
        }
    }
    T { env, ops, _db: db }
}

/// Chat running, voice installed, a protocol-15 helper; `features` is what
/// Sew reports.
fn t_with(features: &[&str]) -> T {
    let t = bare();
    let (st, v) = t.call(&Who::Owner, "/cli/sew/server/enable", json!({"tarballPath": TARBALL}));
    assert_eq!(st, "200 OK", "{v}");
    t.reset();
    let mut h = helper_ok(15, true, k2_root_proto::sew::pinned().version);
    h.version_json.as_mut().unwrap()["namespaces"]["sewrecording"] = json!(true);
    *t.ops.helper.lock().unwrap() = h;
    *t.ops.voice.lock().unwrap() = Some(json!({"installed": true}));
    t.ops.mgmt_status.lock().unwrap()["features"] = json!(features);
    for (u, mib) in [(k2_root_proto::sew::UNIT_DB, 1216u64), (k2_root_proto::sew::UNIT_SEW, 1216), (k2_root_proto::sew::UNIT_MEDIA, 768)] {
        t.ops.units.lock().unwrap().entry(u.to_string()).or_default().memory_max = Some(mib * 1024 * 1024);
    }
    *t.ops.mem.lock().unwrap() = Some(8 * GIB);
    t
}

/// A box on Sew 0.9.0 (it reports `app_recording`).
fn t() -> T {
    t_with(&["app_governed_spaces", "app_recording", "voice_record_cap", "recording_required", "mgmt_recording_reads"])
}

fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.into(), session_id: "s1".into() }
}
fn login(role: Role) -> Who {
    Who::Login { username: "ana".into(), role }
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

fn files() -> Value {
    json!({"recorderTarballPath": REC, "transcriberTarballPath": TRA, "modelFilePath": MODEL})
}

impl T {
    fn call(&self, who: &Who, path: &str, body: Value) -> (String, Value) {
        let r = handle_env(self.env, path, who, body.to_string().as_bytes(), &HashMap::new(), false);
        (r.status.to_string(), serde_json::from_str(&r.body).unwrap())
    }
    fn get(&self, who: &Who, path: &str) -> Value {
        let r = handle_env(self.env, path, who, b"", &HashMap::new(), false);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        serde_json::from_str(&r.body).unwrap()
    }
    /// The owner's enable with a fresh confirm bound to this install.
    fn enable(&self, extra: Value) -> (String, Value) {
        let tok = crate::vault::ensure_test_vault().confirm.mint(CONFIRM_ENABLE, Some(INSTALL_ID), "owner", "vault-password");
        let mut body = files();
        body["confirmToken"] = json!(tok);
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            body[k] = v;
        }
        self.call(&Who::Owner, ENABLE_ROUTE, body)
    }
    /// Forget the calls so far (helper, mgmt and the mgmt bodies together).
    fn reset(&self) {
        self.ops.clear();
        self.ops.mgmt_bodies.lock().unwrap().clear();
    }
    fn recording_calls(&self) -> Vec<String> {
        self.ops.calls.lock().unwrap().iter().map(|c| c.argv.clone()).filter(|a| a.starts_with("engine sew recording")).collect()
    }
    fn policy_posts(&self) -> Vec<Value> {
        let calls = self.ops.mgmt_calls.lock().unwrap().clone();
        let bodies = self.ops.mgmt_bodies.lock().unwrap().clone();
        calls.iter().zip(bodies).filter(|(c, _)| *c == "POST /mgmt/v1/policies").map(|(_, b)| b.unwrap_or(Value::Null)).collect()
    }
}

// ── the gate ─────────────────────────────────────────────────────────────

/// PRD §8 K-a: on Sew 0.8.2's flags every write is `sew_feature_missing`
/// (exit 3 in the CLI) and nothing is staged, installed or set.
#[test]
fn on_sew_without_app_recording_every_write_is_sew_feature_missing() {
    // Sew 0.8.2's thirty-one flags have none of the four.
    let t = t_with(&["app_governed_spaces", "app_participant_links", "principal_erase", "voice_media_path"]);
    let (st, v) = t.enable(json!({}));
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "sew_feature_missing"), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("Sew 0.9.0"), "{v}");
    for (path, body) in [(DISABLE_ROUTE, json!({})), (UNINSTALL_ROUTE, json!({"confirm": true}))] {
        let (st, v) = t.call(&Who::Owner, path, body);
        assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "sew_feature_missing"), "{path}: {v}");
    }
    assert!(t.recording_calls().is_empty(), "{:?}", t.recording_calls());
    assert!(t.policy_posts().is_empty(), "no policy sent");
    // The read says why, so `k2 hostchat recording enable` stops before asking for Touch ID.
    let s = t.get(&Who::Owner, ROUTE);
    assert_eq!((s["ready"]["ok"].as_bool(), s["ready"]["code"].as_str()), (Some(false), Some("sew_feature_missing")), "{s}");
    assert_eq!(s["flags"]["app_recording"], false);
    let p = t.get(&Who::Owner, PREFLIGHT_ROUTE);
    assert_eq!(p["ready"], false);
}

/// Protocol-15 compatibility, the new daemon's side: a protocol-14 helper
/// (or a 15 without the namespace flag) is `helper_outdated`, a clear 409
/// naming protocol 15, and nothing runs. (The older daemon's side, a 15
/// helper serving 14's calls, is in k2-root-helper's sew_tests.)
#[test]
fn a_helper_below_protocol_15_is_helper_outdated_and_nothing_runs() {
    for h in [
        helper_ok(14, true, k2_root_proto::sew::pinned().version),
        {
            let mut h = helper_ok(15, true, k2_root_proto::sew::pinned().version);
            h.version_json.as_mut().unwrap()["namespaces"]["sewrecording"] = json!(false);
            h
        },
    ] {
        let t = t();
        let proto = h.protocol;
        *t.ops.helper.lock().unwrap() = h;
        let (st, v) = t.enable(json!({}));
        assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "helper_outdated"), "{proto}: {v}");
        assert!(v["error"]["hint"].as_str().unwrap().contains("protocol 15"), "{v}");
        assert!(t.recording_calls().is_empty(), "{proto}");
        assert!(t.ops.calls.lock().unwrap().iter().all(|c| !c.argv.contains("recording")), "no recording argv reaches an old helper");
        let pf = t.get(&Who::Owner, PREFLIGHT_ROUTE);
        let helper = pf["checks"].as_array().unwrap().iter().find(|c| c["id"] == "helper").unwrap().clone();
        assert_eq!(helper["status"], "fail");
        assert!(helper["hint"].as_str().unwrap().contains(&format!("{CLI_NAME} root-helper update")), "{helper}");
    }
}

// ── who ──────────────────────────────────────────────────────────────────

/// PRD §8 K-a: an agent, even with Manage chat and voice, gets
/// `person_only` and the card's line; it never stages or installs anything.
#[test]
fn an_agent_gets_person_only_and_the_card_line_never_an_install() {
    let t = t();
    let (st, v) = t.call(&agent("w-it"), ENABLE_ROUTE, files());
    assert_eq!((st.as_str(), code(&v)), ("403 Forbidden", "person_only"), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains(&format!("{CLI_NAME} permission request sew.recording-enable --why")), "{v}");
    let (st, v) = t.call(&agent("w-plain"), ENABLE_ROUTE, files());
    assert_eq!((st.as_str(), code(&v)), ("403 Forbidden", "chat_manage_off"), "{v}");
    let (_, v) = t.call(&Who::Shell { project_id: "w-it".into(), session_id: "s2".into() }, ENABLE_ROUTE, files());
    assert_eq!(code(&v), "person_only", "a K2 terminal is agent-level: {v}");
    let (_, v) = t.call(&login(Role::Member), ENABLE_ROUTE, files());
    assert_eq!(code(&v), "owner_only", "{v}");
    // Even with a confirm token in hand an agent is refused.
    let tok = crate::vault::ensure_test_vault().confirm.mint(CONFIRM_ENABLE, Some(INSTALL_ID), "owner", "vault-password");
    let mut b = files();
    b["confirmToken"] = json!(tok);
    assert_eq!(code(&t.call(&agent("w-it"), ENABLE_ROUTE, b).1), "person_only");
    assert!(t.recording_calls().is_empty() && t.policy_posts().is_empty());
}

/// 0.47.0 (Rosson 12-05): an Owner or Admin turns the recorder on by role,
/// no confirm; a Member and an agent never.
#[test]
fn enable_goes_by_role_with_no_confirm() {
    let t = t();
    let (st, v) = t.call(&login(Role::Member), ENABLE_ROUTE, files());
    assert_eq!(st, "403 Forbidden", "a Member: {v}");
    let (st, v) = t.call(&Who::Agent { project_id: "w".into(), session_id: "s".into() }, ENABLE_ROUTE, files());
    assert_eq!(st, "403 Forbidden", "an agent: {v}");
    assert!(t.recording_calls().is_empty());
    let (st, v) = t.call(&login(Role::Admin), ENABLE_ROUTE, files());
    assert_eq!(st, "200 OK", "an Admin, no confirm: {v}");
    assert_eq!(v["enabled"], true);
}

// ── enable / disable / uninstall ─────────────────────────────────────────

#[test]
fn enable_stages_installs_then_sets_the_org_policy_on() {
    let t = t();
    let (st, v) = t.enable(json!({}));
    assert_eq!(st, "200 OK", "{v}");
    assert_eq!((v["installed"].as_bool(), v["enabled"].as_bool(), v["model"].as_str()), (Some(true), Some(true), Some("test-q8_0")), "{v}");
    let calls: Vec<(String, Option<Vec<u8>>)> =
        t.ops.calls.lock().unwrap().iter().filter(|c| c.argv.starts_with("engine sew recording")).map(|c| (c.argv.clone(), c.stdin.clone())).collect();
    let argv: Vec<&str> = calls.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        argv,
        [
            "engine sew recording plan",
            "engine sew recording status",
            "engine sew recording stage",
            "engine sew recording stage",
            "engine sew recording stage",
            "engine sew recording stage",
            "engine sew recording install",
            "engine sew recording status"
        ]
    );
    let staged: Vec<Vec<u8>> = calls[2..6].iter().map(|(_, s)| s.clone().unwrap()).collect();
    assert_eq!(
        staged,
        [
            fixture("sew-recorder-0.0.2-x86_64-unknown-linux-gnu.tar.gz"),
            fixture("sew-transcriber-0.0.2-x86_64-unknown-linux-gnu.tar.gz"),
            fixture("sew-asr-test-q8_0.gguf"),
            fixture("sew-asr-test-LICENSE.txt")
        ],
        "the model's licence file, from beside --model-file, is staged with it"
    );
    let install: Value = serde_json::from_slice(calls[6].1.as_ref().unwrap()).unwrap();
    assert_eq!(install, json!({"model": "test-q8_0"}), "the pinned model by name, never auto");
    assert_eq!(t.policy_posts(), [json!({"changes": {"recording.enabled": true}})]);
    // k2 hostchat status carries it.
    let s = t.get(&Who::Owner, "/cli/sew/status");
    assert_eq!(s["recording"], json!({"installed": true, "enabled": true, "version": "0.0.2"}), "{s}");
    let r = t.get(&login(Role::Member), ROUTE);
    assert_eq!((r["installed"].as_bool(), r["enabled"].as_bool()), (Some(true), Some(true)), "{r}");
    assert_eq!(r["version"]["recorder"], "0.0.2");
    assert_eq!(r["policies"]["recording.enabled"], true);
    assert_eq!(r["flags"]["app_recording"], true);

    // Again: installed already, so only the policy.
    t.reset();
    let (st, v) = t.enable(json!({}));
    assert_eq!(st, "200 OK", "{v}");
    assert_eq!(v["alreadyInstalled"], true);
    assert!(!t.recording_calls().iter().any(|a| a.ends_with("stage") || a.ends_with("install")), "{:?}", t.recording_calls());
}

/// Rosson 2026-11-10: in K2's own rooms nobody stays in a recorded call
/// unrecorded. Enable sets Sew's `[recording] consent_prompt_timeout_ms` to
/// 60 s through the helper's `engine sew config` (Sew drops a person still
/// `pending` after it), once; status shows it; a second enable sends nothing.
#[test]
fn enable_sets_the_consent_timeout_to_a_minute_once() {
    let t = t();
    let (st, v) = t.enable(json!({}));
    assert_eq!(st, "200 OK", "{v}");
    let configs: Vec<Value> = t
        .ops
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.argv == "engine sew config")
        .map(|c| serde_json::from_slice(c.stdin.as_ref().expect("stdin")).expect("json"))
        .collect();
    assert_eq!(configs, [json!({"recording.consent_prompt_timeout_ms": "60000"})]);
    let req: k2_root_proto::sew::ConfigRequest = serde_json::from_value(configs[0].clone()).expect("the helper's own type takes it");
    assert!(req.validate().is_ok());
    let r = t.get(&Who::Owner, ROUTE);
    assert_eq!(r["consentTimeoutMs"], 60_000, "{r}");
    assert_eq!(r["consentTimeoutError"], Value::Null, "{r}");
    t.reset();
    let (st, _) = t.enable(json!({}));
    assert_eq!(st, "200 OK");
    assert!(!t.ops.calls.lock().unwrap().iter().any(|c| c.argv == "engine sew config"), "set once");
}

/// The Kessel Steward's condition R28 for the model's licence files too: a
/// licence file beside --model-file whose sha256 isn't the pin (or none
/// there) refuses before anything is staged or any Sew step runs.
#[test]
fn a_model_licence_that_isnt_the_pin_refuses_before_any_sew_call() {
    for doctored in [true, false] {
        let t = t();
        if doctored {
            let mut b = fixture("sew-asr-test-LICENSE.txt");
            b.push(b'!');
            t.ops.files.lock().unwrap().insert(MODEL_LICENCE.into(), b);
        } else {
            t.ops.files.lock().unwrap().remove(MODEL_LICENCE);
        }
        let (st, v) = t.enable(json!({}));
        let want = if doctored { ("409 Conflict", "model_sha256_mismatch") } else { ("400 Bad Request", "bad_request") };
        assert_eq!((st.as_str(), code(&v)), want, "doctored={doctored}: {v}");
        assert!(v["error"]["hint"].as_str().unwrap().contains("sew-asr-test-LICENSE.txt"), "names the file: {v}");
        let calls = t.recording_calls();
        assert_eq!(calls, ["engine sew recording plan", "engine sew recording status"], "nothing staged or installed: {calls:?}");
        assert!(t.policy_posts().is_empty());
    }
}

/// The Kessel Steward's condition R28: a model whose sha256 isn't the pin
/// is a hard failure before anything is staged or any Sew step runs; no
/// other model is tried.
#[test]
fn a_model_whose_sha256_isnt_the_pin_refuses_before_any_sew_call() {
    let t = t();
    let mut doctored = fixture("sew-asr-test-q8_0.gguf");
    doctored[0] ^= 1;
    t.ops.files.lock().unwrap().insert(MODEL.into(), doctored);
    let (st, v) = t.enable(json!({}));
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "model_sha256_mismatch"), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("nothing was installed"), "{v}");
    let calls = t.recording_calls();
    assert_eq!(calls, ["engine sew recording plan", "engine sew recording status"], "nothing staged or installed");
    assert!(t.policy_posts().is_empty());
    let r = t.get(&Who::Owner, ROUTE);
    assert_eq!(r["installed"], false);
    assert!(r["lastError"].as_str().unwrap().starts_with("model_sha256_mismatch"), "{r}");
    // The same for a sidecar tarball that isn't the pin.
    let t2 = self::t();
    t2.ops.files.lock().unwrap().insert(REC.into(), fixture("sew-media-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
    let (_, v) = t2.enable(json!({}));
    assert_eq!(code(&v), "sha256_mismatch", "{v}");
    assert!(!t2.recording_calls().iter().any(|a| a.ends_with("stage") || a.ends_with("install")), "{:?}", t2.recording_calls());
}

#[test]
fn disable_keeps_the_recorder_and_uninstall_needs_confirm_and_keeps_recordings() {
    let t = t();
    assert_eq!(t.enable(json!({})).0, "200 OK");
    t.reset();
    let (st, v) = t.call(&agent("w-it"), DISABLE_ROUTE, json!({}));
    assert_eq!(st, "200 OK", "a Manage-Sew agent may turn it off (narrowing): {v}");
    assert_eq!(v["enabled"], false);
    assert!(v["kept"].as_str().unwrap().contains("every recording is kept"), "{v}");
    assert_eq!(t.policy_posts(), [json!({"changes": {"recording.enabled": false}})]);
    assert!(t.recording_calls().is_empty(), "disable flips the policy only: {:?}", t.recording_calls());
    assert_eq!(t.get(&Who::Owner, "/cli/sew/status")["recording"], json!({"installed": true, "enabled": false, "version": "0.0.2"}));

    let (st, v) = t.call(&Who::Owner, UNINSTALL_ROUTE, json!({}));
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "confirm_required"), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("every recording is kept"), "{v}");
    let (st, v) = t.call(&Who::Owner, UNINSTALL_ROUTE, json!({"confirm": true}));
    assert_eq!(st, "200 OK", "{v}");
    assert!(v["kept"].as_str().unwrap().contains("every recording stays"), "{v}");
    assert_eq!(t.recording_calls(), ["engine sew recording uninstall"], "no stage, install or disable");
    assert_eq!(t.get(&Who::Owner, "/cli/sew/status")["recording"], json!({"installed": false, "enabled": false, "version": null}));
    let (_, v) = t.call(&login(Role::Member), UNINSTALL_ROUTE, json!({"confirm": true}));
    assert_eq!(code(&v), "owner_only");
}

// ── install only (prd-home-call-recording-v1 §7, HR-12, HR-24) ───────────

/// Provisioning's step: the owner token installs the recorder with no
/// confirm, and recording stays OFF for people (no org policy is ever
/// sent); status then reads installed true, enabled false. A second run
/// installs nothing again.
#[test]
fn install_only_installs_the_recorder_and_never_turns_recording_on() {
    let t = t();
    let (st, v) = t.call(&Who::Owner, INSTALL_ROUTE, files());
    assert_eq!(st, "200 OK", "the owner token, no confirm: {v}");
    assert_eq!((v["installed"].as_bool(), v["enabled"].as_bool(), v["state"].as_str()), (Some(true), Some(false), Some("installed")), "{v}");
    let argv = t.recording_calls();
    assert!(argv.iter().filter(|a| a.ends_with("recording stage")).count() == 4, "{argv:?}");
    assert!(argv.iter().any(|a| a == "engine sew recording install"), "{argv:?}");
    assert!(t.policy_posts().is_empty(), "recording.enabled is never sent: {:?}", t.policy_posts());
    assert!(!t.ops.mgmt_calls.lock().unwrap().iter().any(|c| c.starts_with("POST")), "no Sew policy write at all");
    let s = t.get(&Who::Owner, ROUTE);
    assert_eq!((s["installed"].as_bool(), s["enabled"].as_bool()), (Some(true), Some(false)), "HR-24: installed, still off: {s}");
    assert_eq!(t.get(&Who::Owner, "/cli/sew/status")["recording"], json!({"installed": true, "enabled": false, "version": "0.0.2"}));

    t.reset();
    let (st, v) = t.call(&Who::Owner, INSTALL_ROUTE, json!({}));
    assert_eq!(st, "200 OK", "{v}");
    assert_eq!((v["alreadyInstalled"].as_bool(), v["enabled"].as_bool()), (Some(true), Some(false)), "{v}");
    assert!(!t.recording_calls().iter().any(|a| a.ends_with("stage") || a.ends_with("install")), "{:?}", t.recording_calls());
    assert!(t.policy_posts().is_empty());
}

/// Who: the owner token or an Owner or Admin login. Any passport (an agent
/// with Manage chat and voice, a K2 terminal) is `person_only` and stages
/// nothing; a Member is `owner_only`.
#[test]
fn install_only_is_people_only_and_agents_never_install() {
    let t = t();
    for who in [agent("w-it"), agent("w-plain"), Who::Shell { project_id: "w-it".into(), session_id: "s2".into() }] {
        let (st, v) = t.call(&who, INSTALL_ROUTE, files());
        assert_eq!((st.as_str(), code(&v)), ("403 Forbidden", "person_only"), "{who:?}: {v}");
        assert!(!v["error"]["hint"].as_str().unwrap().contains("permission request"), "no card offers an install alone: {v}");
    }
    let (_, v) = t.call(&login(Role::Member), INSTALL_ROUTE, files());
    assert_eq!(code(&v), "owner_only", "{v}");
    assert!(t.recording_calls().is_empty() && t.policy_posts().is_empty());
    let (st, v) = t.call(&login(Role::Admin), INSTALL_ROUTE, files());
    assert_eq!(st, "200 OK", "an Admin login: {v}");
    assert_eq!(v["enabled"], false);
    assert!(t.policy_posts().is_empty());
}

/// The same gates as enable: under 8 GiB (or when the model doesn't fit)
/// it is `preflight_failed` and nothing is staged; on a Sew without
/// `app_recording` it is `sew_feature_missing`. Provisioning reads the
/// preflight first and skips with a line (scripts/provision-k2-server.sh).
#[test]
fn install_only_refuses_a_box_that_cant_record_and_changes_nothing() {
    let t = t();
    *t.ops.mem.lock().unwrap() = Some(4 * GIB);
    let p = t.get(&Who::Owner, PREFLIGHT_ROUTE);
    assert_eq!(p["ready"], false, "{p}");
    let (st, v) = t.call(&Who::Owner, INSTALL_ROUTE, files());
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "preflight_failed"), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("8 GiB"), "{v}");
    assert!(!t.recording_calls().iter().any(|a| a.ends_with("stage") || a.ends_with("install")));
    assert!(t.policy_posts().is_empty());

    let t = t_with(&["app_governed_spaces"]);
    let (st, v) = t.call(&Who::Owner, INSTALL_ROUTE, files());
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "sew_feature_missing"), "{v}");
    assert!(t.recording_calls().is_empty());
}

// ── the job a route accepts (install and enable on a thread) ────────────

/// `progress` as `GET /cli/sew/recording` shows it.
fn progress(t: &T) -> Value {
    t.get(&Who::Owner, ROUTE)["progress"].clone()
}

/// Until the spawned job has run (it lets go of the latch at its end).
fn wait_job(t: &T) {
    for _ in 0..2000 {
        if !t.env.latch.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the recording job never finished: {}", progress(t));
}

/// The route as the daemon runs it: the machine on its own thread. The job
/// can't start while the test holds [`JOB_GATE`], so what the test reads
/// first is exactly what a client's first poll after the answer reads.
fn accepted(t: &T, who: &Who, path: &str, before: Option<Value>) -> (Value, Value) {
    if let Some(p) = before {
        update(&t.env, |st| {
            st.progress = Some(p.clone());
            st.last_error = p.get("error").and_then(Value::as_str).map(str::to_string);
        });
    }
    let gate = JOB_GATE.lock().unwrap_or_else(|e| e.into_inner());
    let answer = match route(t.env, path, who, &files(), true) {
        Ok(v) => v,
        Err(f) => panic!("{path}: {} {}", f.code, f.hint),
    };
    let first = progress(t);
    assert!(
        !t.recording_calls().iter().any(|a| a.ends_with("stage") || a.ends_with("install")),
        "no step ran while the gate was held: {:?}",
        t.recording_calls()
    );
    drop(gate);
    wait_job(t);
    (answer, first)
}

/// The fix for a new hosted server whose provisioning saw `recording
/// install` exit 3 a few seconds in while the job went on to succeed: the
/// route's answer `installing` comes with this job's progress already set
/// (`queued`, `running`, its job id), so the first poll never reads null
/// (a fresh box) and never an earlier job's `done` or `error`.
#[test]
fn an_accepted_install_is_running_before_any_step_and_its_own_job_to_the_end() {
    let t = t();
    assert_eq!(progress(&t), Value::Null, "a fresh box has no progress");
    let (answer, first) = accepted(&t, &Who::Owner, INSTALL_ROUTE, None);
    assert_eq!(answer["state"], "installing", "{answer}");
    let job = answer["job"].as_str().expect("the answer names its job");
    assert!(!job.is_empty());
    assert_eq!((first["step"].as_str(), first["result"].as_str(), first["job"].as_str()), (Some("queued"), Some("running"), Some(job)), "{first}");

    let last = progress(&t);
    assert_eq!((last["result"].as_str(), last["job"].as_str()), (Some("done"), Some(job)), "the job's own done: {last}");
    let s = t.get(&Who::Owner, ROUTE);
    assert_eq!((s["installed"].as_bool(), s["enabled"].as_bool()), (Some(true), Some(false)), "{s}");
}

/// An earlier job's `error` (or `done`) is replaced before the route
/// answers: a client never stops on it, and never takes an old `done` for
/// this job's success.
#[test]
fn an_earlier_jobs_done_or_error_is_replaced_before_the_route_answers() {
    // A failed install, then the retry.
    let t1 = t();
    let stale = json!({"step": "install", "result": "error", "error": "helper_error: earlier", "at": 1, "job": "earlier"});
    let (answer, first) = accepted(&t1, &Who::Owner, INSTALL_ROUTE, Some(stale));
    let job = answer["job"].as_str().unwrap();
    assert_ne!(job, "earlier");
    assert_eq!((first["result"].as_str(), first["job"].as_str(), first.get("error")), (Some("running"), Some(job), None), "{first}");
    let last = progress(&t1);
    assert_eq!((last["result"].as_str(), last["job"].as_str()), (Some("done"), Some(job)), "{last}");
    assert_eq!(t1.get(&Who::Owner, ROUTE)["lastError"], Value::Null, "the job's success clears the earlier error");

    // An earlier install's done (no job marker: before this fix), then enable.
    let t2 = t();
    let (answer, first) = accepted(&t2, &login(Role::Admin), ENABLE_ROUTE, Some(json!({"step": null, "result": "done", "at": 1})));
    assert_eq!(answer["state"], "installing", "{answer}");
    let job = answer["job"].as_str().unwrap();
    assert_eq!((first["step"].as_str(), first["result"].as_str(), first["job"].as_str()), (Some("queued"), Some("running"), Some(job)), "{first}");
    let last = progress(&t2);
    assert_eq!((last["result"].as_str(), last["job"].as_str()), (Some("done"), Some(job)), "{last}");
    assert_eq!(t2.get(&Who::Owner, ROUTE)["enabled"], true);
}

/// A job that fails keeps its id on the error, with the reason.
#[test]
fn a_failed_job_keeps_its_id_and_reason() {
    let t = t();
    t.ops.answers.lock().unwrap().entry("engine sew recording install".into()).or_default().push_back(Ok(json!({
        "sewExit": 3, "step": "install", "reason": "model_does_not_fit: 4787 > 4404; models that fit: none"
    })));
    let (answer, first) = accepted(&t, &Who::Owner, INSTALL_ROUTE, Some(json!({"step": null, "result": "done", "at": 1, "job": "earlier"})));
    let job = answer["job"].as_str().unwrap();
    assert_eq!((first["result"].as_str(), first["job"].as_str()), (Some("running"), Some(job)), "{first}");
    let last = progress(&t);
    assert_eq!((last["result"].as_str(), last["job"].as_str(), last["step"].as_str()), (Some("error"), Some(job), Some("install")), "{last}");
    assert!(last["error"].as_str().unwrap().starts_with("model_does_not_fit"), "{last}");
}

/// Inline (tests and a route run without a thread): the answer names the
/// job too, and its progress ends `done` under that id.
#[test]
fn an_inline_install_names_its_job() {
    let t = t();
    let (st, v) = t.call(&Who::Owner, INSTALL_ROUTE, files());
    assert_eq!(st, "200 OK", "{v}");
    let job = v["job"].as_str().expect("the answer names its job");
    let p = progress(&t);
    assert_eq!((p["result"].as_str(), p["job"].as_str()), (Some("done"), Some(job)), "{p}");
}

// ── preflight and Sew's refusals ─────────────────────────────────────────

fn check_of<'a>(p: &'a Value, id: &str) -> &'a Value {
    p["checks"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("no {id} check: {p}"))
}

#[test]
fn every_failed_preflight_check_names_its_fix_and_enable_changes_nothing() {
    let t = t();
    let p = t.get(&Who::Owner, PREFLIGHT_ROUTE);
    assert_eq!(p["ready"], true, "{p}");
    assert_eq!(check_of(&p, "fit")["status"], "ok", "Sew's own 8 GiB table: {p}");
    assert_eq!(check_of(&p, "plan")["status"], "ok");

    *t.ops.mem.lock().unwrap() = Some(4 * GIB);
    *t.ops.voice.lock().unwrap() = Some(json!({"installed": false}));
    *t.ops.disk.lock().unwrap() = Some(5 * GIB);
    let p = t.get(&Who::Owner, PREFLIGHT_ROUTE);
    assert_eq!(p["ready"], false);
    for (id, fix) in [
        ("ram", "at least 8 GiB of RAM".to_string()),
        ("voice", format!("{CLI_NAME} hostchat media install")),
        ("disk", format!("{CLI_NAME} app resources")),
        ("fit", "bigger box".to_string()),
    ] {
        let c = check_of(&p, id);
        assert_eq!(c["status"], "fail", "{id}: {c}");
        assert!(c["hint"].as_str().unwrap().contains(&fix), "{id}: {c}");
    }
    let (st, v) = t.enable(json!({}));
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "preflight_failed"), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap().contains("8 GiB"), "{v}");
    assert!(v["error"]["report"].is_array());
    assert!(!t.recording_calls().iter().any(|a| a.ends_with("stage") || a.ends_with("install")));
}

/// Sew's install refusals (all exit 3), each to a named fix, in Sew's order.
#[test]
fn sews_install_refusals_map_to_named_fixes() {
    for (msg, want) in [
        ("voice is not installed; run sew media install first", "voice_not_installed"),
        ("recording_needs_loopback_media: voice.ops.bind_v4 = 10.0.0.2 is a specific non-loopback address", "recording_needs_loopback_media"),
        ("recording_unpinned_build: this sew build has no baked sidecar pins (a dev build)", "recording_unpinned_build"),
        ("recorder tarball sha256 does not match the pin", "sidecar_sha256_mismatch"),
        ("recording needs at least 8 GiB of RAM; this box has 4096 MiB", "recording_needs_8gib"),
        ("model \"x\" is not a pinned, selectable model of this sew build", "model_unknown"),
        ("model_does_not_fit: 4787 > 4404; models that fit: none", "model_does_not_fit"),
        ("model_sha256_mismatch: /m has sha256 aa, the pin for base-q8_0 is bb", "model_sha256_mismatch"),
        ("service_account_unsafe: sew-recorder has a login shell", "service_account_unsafe"),
        ("refused: this box is K2-managed (k2_managed)", "sew_k2_managed"),
        ("something new", "recording_install_failed"),
    ] {
        let (code, fix) = refusal_of(msg);
        assert_eq!(code, want, "{msg}");
        assert!(!fix.is_empty(), "{want} names a fix");
    }
    // Through the machine: Sew's words and K2's fix together, nothing set.
    let t = t();
    t.ops.answers.lock().unwrap().entry("engine sew recording install".into()).or_default().push_back(Ok(json!({
        "sewExit": 3, "step": "install", "reason": "model_does_not_fit: 4787 > 4404; models that fit: none"
    })));
    let (st, v) = t.enable(json!({}));
    assert_eq!((st.as_str(), code(&v)), ("409 Conflict", "model_does_not_fit"), "{v}");
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("Sew said: model_does_not_fit") && hint.contains("free memory"), "{hint}");
    assert!(t.policy_posts().is_empty(), "no policy without the recorder");
}

#[test]
fn the_routes_are_post_only_with_policy_rows_and_reach_the_handler_for_agents() {
    use crate::routes::route_policy::lookup;
    for p in POST_ROUTES {
        assert!(crate::sew::routes::is_post_route(p), "{p}: POST only (405 on GET before auth)");
        assert!(lookup(p).and_then(|r| r.post).is_some(), "{p}");
        assert!(crate::session_token::is_agent_verb(p), "{p}");
    }
    for p in [ROUTE, PREFLIGHT_ROUTE] {
        assert!(crate::sew::routes::is_route(p) && !crate::sew::routes::is_post_route(p), "{p}");
        assert!(lookup(p).and_then(|r| r.get).is_some(), "{p}");
        assert!(crate::session_token::is_agent_verb(p), "{p}");
    }
}

// ── pin day: the upgrade path (K2 0.46.11, Sew 0.9.0's order) ────────────

const MEDIA: &str = "/home/k2/sew-media.tar.gz";

/// A box on an older release (0.0.1, as a 0.8.x box is on pin day) with
/// voice installed and, when `recorder`, the recorder too. The new
/// sidecars come from the download (`k2 hostchat upgrade` takes no flags
/// for them): a loopback server stands in for GitHub.
fn on_old_release(recorder: bool) -> (T, crate::sew::fetch::test_server::Server, crate::sew::fetch::test_server::Scratch) {
    use crate::sew::fetch::test_server::{Reply, Scratch, Server};
    let t = t();
    if recorder {
        let (st, v) = t.enable(json!({}));
        assert_eq!(st, "200 OK", "{v}");
    }
    t.ops.files.lock().unwrap().insert(MEDIA.into(), fixture("sew-media-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
    *t.ops.on_disk.lock().unwrap() = Some("0.0.1".into());
    crate::sew::store::update(1, |r| r.installed_version = Some("0.0.1".into())).unwrap();
    let s = Server::start();
    let dir = Scratch::new("rec-upgrade");
    *t.ops.release_source.lock().unwrap() =
        crate::sew::fetch::Source { origin: s.origin(), cache_root: Some(dir.0.join("cache").join("sew")) };
    for side in ["sew-recorder", "sew-transcriber"] {
        let f = format!("{side}-0.0.2-x86_64-unknown-linux-gnu.tar.gz");
        s.serve(&format!("/v0.0.2/{f}"), Reply::Bytes(fixture(&f)));
    }
    t.reset();
    (t, s, dir)
}

fn upgrade(t: &T) -> Value {
    use crate::sew::supervisor::{upgrade_begin, upgrade_machine, UpgradeRequest};
    let req = UpgradeRequest { tarball_path: Some(TARBALL.into()), media_tarball_path: Some(MEDIA.into()), dry_run: false, accept_binary: None };
    let (l, from) = upgrade_begin(&t.env, &req).unwrap().unwrap();
    let p = upgrade_machine(&t.env, &req, &from);
    drop(l);
    p
}

/// Sew 0.9.0's upgrade path: `sew upgrade` (the old core swaps in the new
/// one), then `sew media upgrade` through the NEW core (sew and sew-media
/// move together), then, only where recording is installed, `sew recording
/// upgrade` with the new release's pinned recorder and transcriber. A box
/// without the recorder never stages or upgrades one.
#[test]
fn pin_day_upgrade_runs_sew_then_the_engine_then_the_recorder_only_where_installed() {
    {
        let (t, _s, _d) = on_old_release(true);
        let p = upgrade(&t);
        assert_eq!(p["result"], "done", "{p}");
        // A recorder that didn't upgrade is recorded on the row (the upgrade itself stays done).
        assert_eq!(crate::sew::store::load().expect("row").last_error, None, "{p}");
        assert!(p["steps"].get("recording").is_some(), "{p}");
        let calls = t.ops.calls.lock().unwrap().clone();
        let argv: Vec<&str> = calls.iter().map(|c| c.argv.as_str()).collect();
        let at = |a: &str| argv.iter().position(|x| *x == a).unwrap_or_else(|| panic!("{a} never ran: {argv:?}"));
        let (core, media, rec) = (at("engine sew upgrade"), at("engine sew media upgrade"), at("engine sew recording upgrade"));
        assert!(core < media && media < rec, "sew upgrade, then sew media upgrade, then sew recording upgrade: {argv:?}");
        assert_eq!(argv.iter().filter(|a| **a == "engine sew recording upgrade").count(), 1, "{argv:?}");
        let staged: Vec<Vec<u8>> =
            calls[media..rec].iter().filter(|c| c.argv == "engine sew recording stage").map(|c| c.stdin.clone().expect("bytes")).collect();
        assert_eq!(
            staged,
            [fixture("sew-recorder-0.0.2-x86_64-unknown-linux-gnu.tar.gz"), fixture("sew-transcriber-0.0.2-x86_64-unknown-linux-gnu.tar.gz")],
            "the pin's own sidecars, staged after the engine, never a model"
        );
    }
    let (t, _s, _d) = on_old_release(false);
    let p = upgrade(&t);
    assert_eq!(p["result"], "done", "{p}");
    let argv: Vec<String> = t.ops.calls.lock().unwrap().iter().map(|c| c.argv.clone()).collect();
    assert!(argv.iter().any(|a| a == "engine sew media upgrade"), "{argv:?}");
    assert!(
        !argv.iter().any(|a| a == "engine sew recording stage" || a == "engine sew recording upgrade"),
        "no recorder, no recording step: {argv:?}"
    );
    assert!(p["steps"].get("recording").is_none(), "{p}");
}

// ── Sew 0.11.7: the model step and the units note ────────────────────────

/// A box on the old release with the recorder installed, a protocol-20
/// helper that serves `recording set-model`, an installed model whose sha256
/// is NOT this build's pin (as 0.11.5's base-q8_0 is against 0.11.7's), no
/// live recording, and the pinned model and its licence file on the release.
fn on_old_model(serve_model: Option<Vec<u8>>) -> (T, crate::sew::fetch::test_server::Server, crate::sew::fetch::test_server::Scratch) {
    use crate::sew::fetch::test_server::Reply;
    let (t, s, d) = on_old_release(true);
    let mut h = helper_ok(20, true, k2_root_proto::sew::pinned().version);
    h.version_json.as_mut().unwrap()["namespaces"]["sewrecording"] = json!(true);
    h.version_json.as_mut().unwrap()["namespaces"]["sewsetmodel"] = json!(true);
    *t.ops.helper.lock().unwrap() = h;
    t.ops.recording.lock().unwrap()["model_detail"] = json!({"name": "test-q8_0", "sha256": OLD_MODEL_SHA});
    t.ops.mgmt_status.lock().unwrap()["recording"] = json!({"active": 0});
    let m = rec::pinned_asr_model().unwrap();
    if let Some(b) = serve_model {
        s.serve(&format!("/v{}/{}", m.sew_version, m.file), Reply::Bytes(b));
    }
    for l in m.licences {
        s.serve(&format!("/v{}/{}", m.sew_version, l.file), Reply::Bytes(fixture(l.file)));
    }
    (t, s, d)
}

const OLD_MODEL_SHA: &str = "abababababababababababababababababababababababababababababababab";

fn installed_model_sha(t: &T) -> String {
    t.ops.recording.lock().unwrap()["model_detail"]["sha256"].as_str().unwrap_or("").to_string()
}

/// Sew 0.11.7: a model whose sha256 isn't the new release's pin is replaced
/// before the recorder upgrade: the pinned model and its licence file are
/// fetched and checked, staged, and handed to `recording set-model` (Sew
/// writes the file and the transcriber's unit with the new sha256); then the
/// sidecars stage and `recording upgrade` runs, once each.
#[test]
fn a_model_that_isnt_the_pins_is_replaced_before_the_recorder_upgrade() {
    let (t, _s, _d) = on_old_model(Some(fixture("sew-asr-test-q8_0.gguf")));
    let p = upgrade(&t);
    assert_eq!(p["result"], "done", "{p}");
    assert_eq!(crate::sew::store::load().expect("row").last_error, None, "{p}");
    let calls = t.ops.calls.lock().unwrap().clone();
    let rec_calls: Vec<(&str, Option<&Vec<u8>>)> =
        calls.iter().filter(|c| c.argv.starts_with("engine sew recording") && c.argv != "engine sew recording status").map(|c| (c.argv.as_str(), c.stdin.as_ref())).collect();
    let argv: Vec<&str> = rec_calls.iter().map(|(a, _)| *a).collect();
    assert_eq!(
        argv,
        [
            "engine sew recording stage",
            "engine sew recording stage",
            "engine sew recording set-model",
            "engine sew recording stage",
            "engine sew recording stage",
            "engine sew recording upgrade"
        ],
        "the model first, then the sidecars"
    );
    assert_eq!(rec_calls[0].1, Some(&fixture("sew-asr-test-q8_0.gguf")), "the pinned model");
    assert_eq!(rec_calls[1].1, Some(&fixture("sew-asr-test-LICENSE.txt")), "its licence file");
    assert_eq!(installed_model_sha(&t), rec::pinned_asr_model().unwrap().sha256, "Sew now reports the pin's model");
    // The same model already: no model step.
    t.reset();
    assert_eq!(model_step(&t.env, 0), Ok(None));
    assert!(!t.ops.calls.lock().unwrap().iter().any(|c| c.argv == "engine sew recording set-model"));
}

/// Fail-safe: when the new model can't be fetched, or isn't the pin, nothing
/// is staged or handed to Sew and the recorder upgrade doesn't run, so the
/// old model, the transcriber's unit and both sidecars keep working; the row
/// says why. A download that didn't come is pending (tried again); bytes
/// that aren't the pin are a hard failure (not retried).
#[test]
fn a_failed_fetch_or_a_bad_sha_keeps_the_old_model_unit_and_sidecars() {
    let mut doctored = fixture("sew-asr-test-q8_0.gguf");
    doctored[0] ^= 1;
    for (what, served, words, state) in [("not published", None, "not fetched", "pending"), ("not the pin", Some(doctored), "is not the pin", "failed")] {
        let (t, _s, _d) = on_old_model(served);
        let p = upgrade(&t);
        assert_eq!(p["result"], "done", "{what}: the core upgrade stands: {p}");
        let argv: Vec<String> = t.ops.calls.lock().unwrap().iter().map(|c| c.argv.clone()).collect();
        for never in ["engine sew recording stage", "engine sew recording set-model", "engine sew recording upgrade"] {
            assert!(!argv.iter().any(|a| a == never), "{what}: {never} ran: {argv:?}");
        }
        let e = crate::sew::store::load().expect("row").last_error.unwrap_or_default();
        assert!(e.contains(words) && e.contains("stay as they were") && e.contains(OLD_MODEL_SHA), "{what}: {e}");
        assert_eq!(installed_model_sha(&t), OLD_MODEL_SHA, "{what}: the old model stays");
        assert_eq!(load(&t.env).model_step.map(|m| m.state).as_deref(), Some(state), "{what}");
    }
    // A helper that can't replace the model: the same, and it says so.
    let (t, _s, _d) = on_old_model(Some(fixture("sew-asr-test-q8_0.gguf")));
    t.ops.helper.lock().unwrap().version_json.as_mut().unwrap()["namespaces"]["sewsetmodel"] = json!(false);
    let _ = upgrade(&t);
    assert!(!t.ops.calls.lock().unwrap().iter().any(|c| c.argv == "engine sew recording upgrade" || c.argv == "engine sew recording stage"));
    let e = crate::sew::store::load().expect("row").last_error.unwrap_or_default();
    assert!(e.contains("can't replace it") && e.contains("stay as they were"), "{e}");
}

/// The transcriber restarts only with no live recording: the model step
/// waits (5 s polls) while Sew counts one, goes on once there is none, and
/// after the whole wait leaves everything as it is.
#[test]
fn the_model_step_waits_while_a_recording_is_live() {
    use crate::sew::ops::MgmtError;
    let (t, _s, _d) = on_old_model(Some(fixture("sew-asr-test-q8_0.gguf")));
    // Three answers with a live recording, then none.
    let live = json!({"recording": {"active": 1}});
    for _ in 0..3 {
        t.ops.mgmt_answers.lock().unwrap().entry("GET /mgmt/v1/status".into()).or_default().push_back(Ok::<Value, MgmtError>(live.clone()));
    }
    let t0 = t.env.ops.now();
    assert_eq!(wait_no_recording(&t.env, MODEL_IDLE_WAIT_S), Ok(()));
    assert_eq!(t.env.ops.now() - t0, 15, "three 5 s waits");
    // Live for the whole wait: never handed to Sew.
    t.ops.mgmt_status.lock().unwrap()["recording"] = json!({"active": 1});
    let t0 = t.env.ops.now();
    let p = upgrade(&t);
    assert_eq!(p["result"], "done", "{p}");
    assert!(t.env.ops.now() - t0 >= MODEL_IDLE_WAIT_S as i64, "it waited the whole {MODEL_IDLE_WAIT_S} s");
    let argv: Vec<String> = t.ops.calls.lock().unwrap().iter().map(|c| c.argv.clone()).collect();
    assert!(!argv.iter().any(|a| a == "engine sew recording set-model" || a == "engine sew recording upgrade"), "{argv:?}");
    let e = crate::sew::store::load().expect("row").last_error.unwrap_or_default();
    assert!(e.contains("no live recording") && e.contains("1 recording(s) live") && e.contains("stay as they were"), "{e}");
    assert_eq!(installed_model_sha(&t), OLD_MODEL_SHA);
}

/// The units note: across a release whose units changed, a protocol-20
/// helper that rewrote them first leaves no note; a failed rewrite, or an
/// older helper, is named (the upgrade stands); an upgrade without a units
/// change never notes anything.
#[test]
fn the_units_note_names_a_rewrite_that_didnt_happen() {
    use crate::sew::supervisor::units_note;
    let t = t();
    let mut h = helper_ok(20, true, k2_root_proto::sew::pinned().version);
    h.version_json.as_mut().unwrap()["namespaces"]["sewunitsreconf"] = json!(true);
    *t.ops.helper.lock().unwrap() = h;
    let done = json!({"sewExit": 0, "unitsReconfigured": {"sewExit": 0, "sew": {"ok": true}}});
    let failed = json!({"sewExit": 0, "unitsReconfigured": {"sewExit": 1, "reason": "regenerate failed"}});
    k2_root_proto::sew::with_units_changed(&["0.0.2"], || {
        assert_eq!(units_note(&t.env, "0.0.1", "0.0.2", &done), None);
        let n = units_note(&t.env, "0.0.1", "0.0.2", &failed).expect("a note");
        assert!(n.contains("regenerate failed") && n.contains("hostchat reconfigure"), "{n}");
        let n = units_note(&t.env, "0.0.1", "0.0.2", &json!({"sewExit": 0})).expect("a note");
        assert!(n.contains("did not say"), "{n}");
        t.ops.helper.lock().unwrap().version_json.as_mut().unwrap()["namespaces"]["sewunitsreconf"] = json!(false);
        let n = units_note(&t.env, "0.0.1", "0.0.2", &done).expect("a note");
        assert!(n.contains("older than protocol 20"), "{n}");
    });
    assert_eq!(units_note(&t.env, "0.0.1", "0.0.2", &failed), None, "no units change on this upgrade");
}

/// A box whose upgrade deferred the model step (a recording was live for the
/// whole wait): the core is the pin, the old model and unit keep working,
/// and the step is recorded as pending in K2's own record.
fn deferred() -> (T, crate::sew::fetch::test_server::Server, crate::sew::fetch::test_server::Scratch) {
    let (t, s, d) = on_old_model(Some(fixture("sew-asr-test-q8_0.gguf")));
    t.ops.mgmt_status.lock().unwrap()["recording"] = json!({"active": 1});
    let p = upgrade(&t);
    assert_eq!(p["result"], "done", "{p}");
    let ms = load(&t.env).model_step.expect("recorded");
    assert_eq!(ms.state, "pending", "{ms:?}");
    assert!(ms.reason.contains("no live recording") && ms.next_try > t.env.ops.now(), "{ms:?}");
    assert_eq!(installed_model_sha(&t), OLD_MODEL_SHA);
    t.ops.mgmt_status.lock().unwrap()["recording"] = json!({"active": 0});
    t.reset();
    (t, s, d)
}

fn ran(t: &T, argv: &str) -> usize {
    t.ops.calls.lock().unwrap().iter().filter(|c| c.argv == argv).count()
}

/// The deferred step is tried again: at the daemon's next start at once,
/// and by the health loop only once its next try is due. The step clears
/// when Sew takes the model; the recorder upgrade follows.
#[test]
fn a_deferred_model_step_is_retried_at_the_next_start_and_by_the_loop_when_due() {
    let (t, _s, _d) = deferred();
    assert_eq!(model_retry_tick(&t.env, false), None, "not due yet");
    assert_eq!(ran(&t, "engine sew recording set-model"), 0);
    // The daemon's start pass (what spawn_background runs before its loop).
    let boot = crate::sew::supervisor::boot_pass(&t.env);
    let note = boot["modelStep"].as_str().expect("at start: tried at once").to_string();
    assert!(note.contains("speech model is Sew"), "{boot}");
    assert_eq!((ran(&t, "engine sew recording set-model"), ran(&t, "engine sew recording upgrade")), (1, 1));
    assert_eq!(installed_model_sha(&t), rec::pinned_asr_model().unwrap().sha256);
    assert_eq!(load(&t.env).model_step, None, "done: cleared");
    assert_eq!(model_retry_tick(&t.env, true), None, "nothing pending");
    // The loop: due after MODEL_RETRY_EVERY_S, still pending while live.
    let (t, _s, _d) = deferred();
    t.ops.mgmt_status.lock().unwrap()["recording"] = json!({"active": 1});
    *t.ops.clock.lock().unwrap() += MODEL_RETRY_EVERY_S;
    let why = model_retry_tick(&t.env, false).expect("due");
    assert!(why.contains("1 recording(s) live") && why.contains("tried again"), "{why}");
    assert_eq!(ran(&t, "engine sew recording set-model"), 0, "never with a recording live");
    assert_eq!(load(&t.env).model_step.map(|m| (m.state, m.attempts)), Some(("pending".into(), 2)));
    // Not while a lifecycle step holds the latch.
    *t.ops.clock.lock().unwrap() += MODEL_RETRY_EVERY_S;
    t.ops.mgmt_status.lock().unwrap()["recording"] = json!({"active": 0});
    let l = crate::sew::supervisor::begin(&t.env).unwrap();
    assert_eq!(model_retry_tick(&t.env, false), None);
    drop(l);
    assert!(model_retry_tick(&t.env, false).is_some());
    assert_eq!(load(&t.env).model_step, None);
}

/// "Already current" is the core AND the model: with the core at the pin
/// and the model step pending (or Sew's model not the pin), `hostchat
/// upgrade` runs only the recording step (no `sew upgrade`); once the model
/// is the pin it answers alreadyCurrent again.
#[test]
fn an_upgrade_with_the_core_current_runs_the_pending_model_step() {
    use crate::sew::supervisor::{upgrade_begin, UpgradeRequest};
    let (t, _s, _d) = deferred();
    let p = upgrade(&t);
    assert_eq!(p["result"], "done", "{p}");
    assert_eq!(p["recordingOnly"], true, "{p}");
    assert_eq!(ran(&t, "engine sew upgrade"), 0, "the core is the pin: no sew upgrade");
    assert_eq!((ran(&t, "engine sew recording set-model"), ran(&t, "engine sew recording upgrade")), (1, 1));
    assert_eq!(load(&t.env).model_step, None);
    let req = UpgradeRequest { tarball_path: Some(TARBALL.into()), media_tarball_path: Some(MEDIA.into()), dry_run: false, accept_binary: None };
    match upgrade_begin(&t.env, &req).unwrap() {
        Err(v) => assert_eq!(v["alreadyCurrent"], true, "{v}"),
        Ok(_) => panic!("the model is the pin: already current"),
    }
    // Nothing pending, but Sew's model isn't the pin: not current either.
    t.ops.recording.lock().unwrap()["model_detail"]["sha256"] = json!(OLD_MODEL_SHA);
    assert!(model_behind(&t.env));
    match upgrade_begin(&t.env, &req).unwrap() {
        Ok((l, from)) => {
            assert_eq!(from, k2_root_proto::sew::pinned().version);
            drop(l);
        }
        Err(v) => panic!("the model isn't the pin: not current: {v}"),
    }
}

/// `hostchat status` and `hostchat recording status` say plainly that the
/// model step is pending and why; a hard failure says failed and is never
/// retried by the loop or at start.
#[test]
fn status_shows_the_pending_model_step_and_a_failed_one_is_not_retried() {
    let (t, _s, _d) = deferred();
    let r = t.get(&Who::Owner, ROUTE);
    assert_eq!(r["modelStep"]["state"], "pending", "{r}");
    assert!(r["modelStep"]["reason"].as_str().unwrap().contains("no live recording"), "{r}");
    let s = t.get(&Who::Owner, "/cli/sew/status");
    assert_eq!(s["recording"]["modelStep"]["state"], "pending", "{s}");
    // A file that isn't the pin: failed, not retried.
    let mut doctored = fixture("sew-asr-test-q8_0.gguf");
    doctored[0] ^= 1;
    let (t, _s, _d) = on_old_model(Some(doctored));
    let _ = upgrade(&t);
    assert_eq!(load(&t.env).model_step.map(|m| m.state).as_deref(), Some("failed"));
    t.reset();
    *t.ops.clock.lock().unwrap() += MODEL_RETRY_EVERY_S;
    assert_eq!(model_retry_tick(&t.env, true), None);
    assert_eq!(model_retry_tick(&t.env, false), None);
    assert!(!t.ops.calls.lock().unwrap().iter().any(|c| c.argv.starts_with("engine sew recording stage")));
    assert_eq!(t.get(&Who::Owner, ROUTE)["modelStep"]["state"], "failed");
}

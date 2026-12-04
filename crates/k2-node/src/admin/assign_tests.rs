//! `servers.assign` and `servers.max` through the root executor
//! (prd-compute-share-by-assign-v1 §5.9, §9; tests U2–U6). Real
//! signatures, temp dirs, no root. Every refusal has its own test, and
//! each one leaves `servers.toml`, the enrol file and the offer book as
//! they were.

use k2_node_proto::admin::{code, ApprovalSigner, Class};
use k2_node_proto::assign::{self as pa, AssignArgs, AssignServer, AssignStatement};
use k2_node_proto::crypto::{self, SigningKey};
use k2_node_proto::share::{self, codes, ShareLimits, ShareState, Trust};
use serde_json::{json, Value};

use super::servers::{read_assigned, read_enroll, read_file};
use super::tests::{Rig, NOW};

/// A rig at `level` whose node is walled (this OS's wall), enrolled with
/// its owner (the rig's controller), and a partner key.
fn rig(level: &str) -> (Rig, SigningKey) {
    let r = Rig::new(level);
    let layout = r.exec.paths.layout();
    std::fs::write(layout.policy(), "max_parallel = 2\n").unwrap();
    let pin = crate::identity::Pin {
        controller_fp: r.ctl.fingerprint(),
        controller_public_key_pem: r.ctl.spki_pem(),
        routes: vec!["https://rosita.k2.dev".into()],
        node_id: "n0".into(),
        name: "rig7-lx".into(),
        enrolled_at: 1,
        sas: "0".into(),
        revoked: false,
        revoked_reason: None,
        labels: Default::default(),
        confirmed: true,
    };
    crate::identity::write_pin(&layout.pin(), &pin).unwrap();
    let wall = if cfg!(target_os = "macos") {
        k2_node_proto::health::WALL_SEATBELT
    } else {
        super::jobs::write_jobs(&layout.config, &super::jobs::JobsFile { job_user: "k2job".into(), tenants: Default::default(), microvm: None }).unwrap();
        k2_node_proto::health::WALL_JOB_USER
    };
    crate::status::write(&layout.status(), &crate::status::Status { wall: wall.into(), ..Default::default() }).unwrap();
    (r, SigningKey::generate().unwrap())
}

fn statement(r: &Rig, partner: &SigningKey, trust: Trust) -> AssignStatement {
    AssignStatement {
        domain: pa::DOMAIN_ASSIGN.into(),
        v: pa::ASSIGN_V,
        assign_id: crypto::random_id().unwrap()[..32].to_string(),
        node_fp: r.node_fp.clone(),
        owner_fp: r.ctl.fingerprint(),
        server: AssignServer { host: "partner.k2.dev".into(), controller_fp: partner.fingerprint() },
        trust,
        limits: ShareLimits::new_server(trust, cfg!(target_os = "macos")),
        for_secs: 7 * 86400,
        priority: false,
        valid_until: NOW + pa::DEFAULT_VALID_SECS,
        approved_at: NOW - 60,
    }
}

fn args_with(s: &AssignStatement, signer: &ApprovalSigner) -> Value {
    serde_json::to_value(AssignArgs {
        statement: s.clone(),
        sig: crypto::b64(&signer.sign(&s.message().unwrap())),
        url: AssignArgs::url_for(&s.server.host),
        code_binding: "SECRET-BINDING".into(),
        code_prefix: s.server.controller_fp[..16].to_string(),
    })
    .unwrap()
}

/// What a refusal must leave alone.
fn snapshot(r: &Rig) -> (Option<String>, Option<String>, String) {
    let layout = r.exec.paths.layout();
    (
        std::fs::read_to_string(layout.config.join(share::SERVERS_FILE)).ok(),
        std::fs::read_to_string(super::servers::enroll_path(&layout.config)).ok(),
        format!("{:?}", read_assigned(&r.exec.paths.state_dir).unwrap()),
    )
}

/// Send an assign as the controller (a plain controller-signed command,
/// as the owner server sends it).
fn send(r: &Rig, args: Value) -> k2_node_proto::admin::AdminResult {
    let mut c = r.cmd(pa::VERB_ASSIGN, args);
    c.class = Class::Privileged;
    r.run(&r.sign(&c))
}

fn refused(r: &Rig, args: Value, want: &str) {
    let before = snapshot(r);
    let res = send(r, args);
    assert_eq!(res.state, "refused", "{res:?}");
    assert_eq!(res.code.as_deref(), Some(want), "{res:?}");
    assert_eq!(snapshot(r), before, "a refused assign writes nothing");
}

/// U5 + the happy path: at `policy` the signed offer adds a pending line
/// pinned to the partner's full key, with the offer id, and no code ever
/// reaches the audit.
#[test]
fn policy_takes_a_signed_offer() {
    let (r, partner) = rig("policy");
    let s = statement(&r, &partner, Trust::Own);
    let res = send(&r, args_with(&s, &r.owner));
    assert_eq!(res.state, "done", "{res:?}");
    assert_eq!(res.result["assign_id"], s.assign_id);
    let layout = r.exec.paths.layout();
    let f = read_file(&layout.config).unwrap().unwrap();
    let e = f.entry(1).unwrap();
    assert_eq!((e.label.as_str(), e.state, e.trust), ("partner.k2.dev", ShareState::Pending, Trust::Own));
    assert_eq!(e.added_by, format!("owner-assign:{}", s.assign_id));
    assert_eq!(e.fp_prefix, partner.fingerprint()[..16]);
    assert_eq!(e.limits(), s.limits);
    assert_eq!(e.expires_at, Some(NOW + 7 * 86400));
    let en = read_enroll(&layout.config).unwrap().unwrap();
    assert_eq!(en.fp.as_deref(), Some(partner.fingerprint().as_str()), "the enrol pins the full key");
    assert_eq!(en.url, "https://partner.k2.dev");
    assert!(!std::fs::read_to_string(r.exec.paths.audit()).unwrap().contains("SECRET-BINDING"), "the binding never reaches the audit");
    assert!(read_assigned(&r.exec.paths.state_dir).unwrap().ids.contains_key(&s.assign_id));
}

/// §5.9 check 1 (U5): `off` refuses it, and `servers.add` stays `full`
/// (at `policy`, even with the owner's per-command approval).
#[test]
fn off_refuses_and_the_code_add_stays_full() {
    let (r, partner) = rig("off");
    refused(&r, args_with(&statement(&r, &partner, Trust::Own), &r.owner), code::REMOTE_ADMIN_OFF);
    let (r, partner) = rig("policy");
    let add = json!({"url": "https://partner.k2.dev", "code_binding": "b", "fp_prefix": &partner.fingerprint()[..16], "trust": "own"});
    let res = r.run(&r.approve(r.cmd("servers.add", add)));
    assert_eq!(res.code.as_deref(), Some(code::REMOTE_ADMIN_OFF), "{res:?}");
}

/// Check 2: only the pinned approval key, only under the assign domain,
/// and every field is covered.
#[test]
fn the_signature_must_be_the_owners() {
    let (r, partner) = rig("policy");
    let s = statement(&r, &partner, Trust::Own);
    // Another approval key.
    refused(&r, args_with(&s, &ApprovalSigner::generate().unwrap()), pa::codes::BAD_SIGNATURE);
    // A field changed after signing.
    let mut v = args_with(&s, &r.owner);
    v["statement"]["limits"]["max_running"] = json!(2);
    refused(&r, v, pa::codes::BAD_SIGNATURE);
    // The owner's key over the same bytes under the command domain (a
    // per-command approval) never stands in for the offer's.
    let mut v = args_with(&s, &r.owner);
    v["sig"] = crypto::b64(&r.owner.sign(&k2_node_proto::admin::owner_message(&s.canonical().unwrap()))).into();
    refused(&r, v, pa::codes::BAD_SIGNATURE);
    // A command-level sig_o next to a bad statement signature: still refused.
    let mut v = args_with(&s, &ApprovalSigner::generate().unwrap());
    v["code_binding"] = "b2".into();
    let mut c = r.cmd(pa::VERB_ASSIGN, v);
    c.class = Class::Privileged;
    let res = r.run(&r.approve(c));
    assert_eq!(res.code.as_deref(), Some(pa::codes::BAD_SIGNATURE), "{res:?}");
}

/// Check 3: this owner, this node.
#[test]
fn the_offer_names_this_owner_and_this_node() {
    let (r, partner) = rig("policy");
    let mut s = statement(&r, &partner, Trust::Own);
    s.owner_fp = SigningKey::generate().unwrap().fingerprint();
    refused(&r, args_with(&s, &r.owner), code::WRONG_NODE);
    let mut s = statement(&r, &partner, Trust::Own);
    s.node_fp = SigningKey::generate().unwrap().fingerprint();
    refused(&r, args_with(&s, &r.owner), code::WRONG_NODE);
}

/// Check 4: an expired offer.
#[test]
fn an_expired_offer_is_refused() {
    let (r, partner) = rig("policy");
    let mut s = statement(&r, &partner, Trust::Own);
    s.approved_at = NOW - pa::DEFAULT_VALID_SECS - 1000;
    s.valid_until = NOW - k2_node_proto::admin::CLOCK_SKEW_SECS - 1;
    refused(&r, args_with(&s, &r.owner), pa::codes::OFFER_EXPIRED);
}

/// Check 6: the url and the code must be the statement's partner.
#[test]
fn the_url_and_code_are_the_partners() {
    let (r, partner) = rig("policy");
    let s = statement(&r, &partner, Trust::Own);
    let mut v = args_with(&s, &r.owner);
    v["url"] = "https://evil.k2.dev".into();
    refused(&r, v, code::BAD_ARGS);
    let mut v = args_with(&s, &r.owner);
    v["code_prefix"] = "0000000000000000".into();
    refused(&r, v, code::BAD_ARGS);
}

/// Check 7: the walls. No job wall: refused. `team` without the
/// per-tenant wall (no root in tests, or a Mac): refused.
#[test]
fn the_walls_hold() {
    let (r, partner) = rig("policy");
    refused(&r, args_with(&statement(&r, &partner, Trust::Team), &r.owner), codes::TEAM_NEEDS_TENANT_WALL);
    let layout = r.exec.paths.layout();
    crate::status::write(&layout.status(), &crate::status::Status { wall: "none".into(), ..Default::default() }).unwrap();
    refused(&r, args_with(&statement(&r, &partner, Trust::Own), &r.owner), codes::TENANT_NEEDS_JOB_WALL);
}

/// Check 8: the owner's cap, a pending add, an existing server.
#[test]
fn room_cap_pending_and_exists() {
    let (r, partner) = rig("policy");
    // The owner caps the node at 1 (itself): no room.
    let res = r.run(&r.sign(&r.cmd(pa::VERB_MAX, json!({"max": 1}))));
    assert_eq!(res.state, "done", "lowering the cap is the controller's word: {res:?}");
    refused(&r, args_with(&statement(&r, &partner, Trust::Own), &r.owner), codes::MAX_SERVERS_REACHED);
    // Raised again (the owner's approval): it fits.
    assert_eq!(r.run(&r.approve(r.cmd(pa::VERB_MAX, json!({"max": null})))).state, "done");
    assert_eq!(send(&r, args_with(&statement(&r, &partner, Trust::Own), &r.owner)).state, "done");
    // A second offer while the first is pending.
    let other = SigningKey::generate().unwrap();
    let mut s2 = statement(&r, &other, Trust::Own);
    s2.server.host = "zoe.k2.dev".into();
    refused(&r, args_with(&s2, &r.owner), codes::SERVER_ADD_PENDING);
}

/// Check 5 (U3): a used offer is never used again: after its line went
/// active, after a revoke, and after an executor restart. A line that
/// dropped unconfirmed (the partner was offline) may be sent again.
#[test]
fn an_offer_is_used_once() {
    let (r, partner) = rig("policy");
    let s = statement(&r, &partner, Trust::Own);
    assert_eq!(send(&r, args_with(&s, &r.owner)).state, "done");
    // While its line is pending: the same offer again is refused.
    refused(&r, args_with(&s, &r.owner), code::REPLAYED);
    // The line drops after its 10 minutes (no confirm): a retry with a
    // fresh code is allowed.
    r.plat.now.store(NOW + share::PENDING_SECS + 1, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(r.exec.handle_servers_op(super::exec::ServersOp::Prune).state, "done");
    let mut retry = args_with(&s, &r.owner);
    retry["code_binding"] = "FRESH".into();
    let res = send(&r, retry);
    assert_eq!(res.state, "done", "an unconfirmed offer may be sent again: {res:?}");
    // The partner confirms: the line goes active and the offer is spent.
    let layout = r.exec.paths.layout();
    let slot = read_file(&layout.config).unwrap().unwrap().servers.iter().find(|e| e.label == "partner.k2.dev").unwrap().slot;
    let pin = crate::identity::Pin {
        controller_fp: partner.fingerprint(),
        controller_public_key_pem: partner.spki_pem(),
        routes: vec!["https://partner.k2.dev".into()],
        node_id: "n1".into(),
        name: "rig7-lx".into(),
        enrolled_at: NOW + share::PENDING_SECS + 1,
        sas: "1".into(),
        revoked: false,
        revoked_reason: None,
        labels: Default::default(),
        confirmed: true,
    };
    crate::identity::write_tenant_pin(&layout.tenant(slot).pin(), &pin, &Default::default()).unwrap();
    assert_eq!(r.exec.handle_servers_op(super::exec::ServersOp::Prune).state, "done");
    assert_eq!(read_file(&layout.config).unwrap().unwrap().entry(slot).unwrap().state, ShareState::Active);
    assert!(read_assigned(&r.exec.paths.state_dir).unwrap().ids[&s.assign_id].spent);
    // Revoke and wipe it: the same offer can't bring it back, even from a
    // fresh executor on the same files (a restart).
    let res = r.run(&r.sign(&r.cmd("servers.revoke", json!({"server": format!("slot:{slot}"), "wipe": true}))));
    assert_eq!(res.state, "done", "{res:?}");
    let again = super::exec::Executor::new(r.exec.paths.clone(), r.plat.clone());
    let before = snapshot(&r);
    let mut c = r.cmd(pa::VERB_ASSIGN, args_with(&s, &r.owner));
    c.class = Class::Privileged;
    let res = again.handle_command(&r.sign(&c));
    assert_eq!(res.code.as_deref(), Some(code::REPLAYED), "{res:?}");
    assert_eq!(snapshot(&r), before);
}

/// A revoke before the confirm spends the offer too.
#[test]
fn a_revoke_while_pending_spends_the_offer() {
    let (r, partner) = rig("policy");
    let s = statement(&r, &partner, Trust::Own);
    assert_eq!(send(&r, args_with(&s, &r.owner)).state, "done");
    let res = r.run(&r.sign(&r.cmd("servers.revoke", json!({"server": "partner.k2.dev", "wipe": true}))));
    assert_eq!(res.state, "done", "{res:?}");
    refused(&r, args_with(&s, &r.owner), code::REPLAYED);
}

/// Check 9: limits that don't validate.
#[test]
fn bad_limits_are_refused() {
    let (r, partner) = rig("policy");
    let mut s = statement(&r, &partner, Trust::Own);
    s.limits.max_running = 0;
    refused(&r, args_with(&s, &r.owner), code::BAD_ARGS);
}

/// U6: `servers.max` lowers on the controller's word, raises and clears
/// only with the owner's approval; the old default 3 reads as no cap.
#[test]
fn the_cap_lowers_at_once_and_raises_with_approval() {
    let (r, _) = rig("policy");
    let cfg = &r.exec.paths.config_dir;
    assert_eq!(super::servers::current_cap(cfg).unwrap(), None, "no cap by default");
    assert_eq!(r.run(&r.sign(&r.cmd(pa::VERB_MAX, json!({"max": 4})))).state, "done");
    assert_eq!(super::servers::current_cap(cfg).unwrap(), Some(4));
    for raise in [json!({"max": 6}), json!({"max": null})] {
        let res = r.run(&r.sign(&r.cmd(pa::VERB_MAX, raise.clone())));
        assert_eq!(res.code.as_deref(), Some(code::APPROVAL_REQUIRED), "{raise}: {res:?}");
    }
    assert_eq!(super::servers::current_cap(cfg).unwrap(), Some(4), "nothing raised");
    assert_eq!(r.run(&r.approve(r.cmd(pa::VERB_MAX, json!({"max": 6})))).state, "done");
    assert_eq!(super::servers::current_cap(cfg).unwrap(), Some(6));
    assert!(r.run(&r.sign(&r.cmd(pa::VERB_MAX, json!({"max": 9})))).code.is_some(), "1-8 only");
    // A pre-0.46.20 servers.toml that says 3 (the old default) with no
    // owner cap in queue.toml: no cap.
    std::fs::remove_file(cfg.join(crate::queue_file::QUEUE_FILE)).unwrap();
    let mut f = k2_node_proto::share::ServersFile::new(&r.ctl.fingerprint(), "rosita.k2.dev", ShareLimits::owner(2, 4, 8, 40, share::Network::On), 3, NOW, "local:t");
    super::servers::write_file(cfg, &f).unwrap();
    assert_eq!(super::servers::current_cap(cfg).unwrap(), None, "the old 3 is no cap");
    f.max_servers = 5;
    super::servers::write_file(cfg, &f).unwrap();
    assert_eq!(super::servers::current_cap(cfg).unwrap(), Some(5), "a hand-set cap stays");
}

/// The executor's class for `servers.max` comes from the files, never the
/// controller's label.
#[test]
fn the_cap_class_is_the_executors() {
    let (r, _) = rig("policy");
    assert_eq!(r.exec.classify(pa::VERB_MAX, &json!({"max": 3})).unwrap(), Class::Operate);
    assert_eq!(r.exec.classify(pa::VERB_MAX, &json!({"max": null})).unwrap(), Class::Operate, "no cap to no cap");
    r.run(&r.sign(&r.cmd(pa::VERB_MAX, json!({"max": 3}))));
    assert_eq!(r.exec.classify(pa::VERB_MAX, &json!({"max": null})).unwrap(), Class::Privileged);
    assert_eq!(r.exec.classify(pa::VERB_MAX, &json!({"max": 4})).unwrap(), Class::Privileged);
}

/// S2: a line promoted by any path spends its offer: here the promotion
/// that `servers.add` runs before it adds (not the prune tick); the same
/// offer is then refused, even from a fresh executor (a restart).
#[test]
fn every_promotion_spends_the_offer() {
    let (r, partner) = rig("full");
    let s = statement(&r, &partner, Trust::Own);
    assert_eq!(send(&r, args_with(&s, &r.owner)).state, "done");
    let layout = r.exec.paths.layout();
    let slot = read_file(&layout.config).unwrap().unwrap().servers.iter().find(|e| e.label == "partner.k2.dev").unwrap().slot;
    let pin = crate::identity::Pin {
        controller_fp: partner.fingerprint(),
        controller_public_key_pem: partner.spki_pem(),
        routes: vec!["https://partner.k2.dev".into()],
        node_id: "n1".into(),
        name: "rig7-lx".into(),
        enrolled_at: NOW + 1,
        sas: "1".into(),
        revoked: false,
        revoked_reason: None,
        labels: Default::default(),
        confirmed: true,
    };
    crate::identity::write_tenant_pin(&layout.tenant(slot).pin(), &pin, &Default::default()).unwrap();
    assert!(!read_assigned(&r.exec.paths.state_dir).unwrap().ids[&s.assign_id].spent);
    let other = SigningKey::generate().unwrap();
    let add = json!({"url": "https://other.k2.dev", "code_binding": "b", "fp_prefix": &other.fingerprint()[..16], "trust": "own"});
    let res = r.run(&r.approve(r.cmd("servers.add", add)));
    assert_eq!(res.state, "done", "{res:?}");
    assert_eq!(read_file(&layout.config).unwrap().unwrap().entry(slot).unwrap().state, ShareState::Active, "promoted by the add");
    assert!(read_assigned(&r.exec.paths.state_dir).unwrap().ids[&s.assign_id].spent, "the add's promotion spends the offer");
    let again = super::exec::Executor::new(r.exec.paths.clone(), r.plat.clone());
    let mut c = r.cmd(pa::VERB_ASSIGN, args_with(&s, &r.owner));
    c.class = Class::Privileged;
    assert_eq!(again.handle_command(&r.sign(&c)).code.as_deref(), Some(code::REPLAYED));
}

/// S3: the Priority word is written as the owner signed it, `false`
/// included: an older `queue.toml` word for the same key prefix (from a
/// server that used that key before) never carries over.
#[test]
fn priority_is_written_as_signed() {
    let (r, partner) = rig("policy");
    let layout = r.exec.paths.layout();
    let key: String = partner.fingerprint().chars().take(16).collect();
    std::fs::write(crate::queue_file::path(&layout.config), format!("[servers.{key}]\npriority = true\n")).unwrap();
    let s = statement(&r, &partner, Trust::Own);
    assert!(!s.priority);
    assert_eq!(send(&r, args_with(&s, &r.owner)).state, "done");
    let q = crate::queue_file::read(&layout.config).unwrap();
    assert_eq!(q.servers.get(&key).and_then(|x| x.priority), Some(false), "the signed false, not the old true");
}

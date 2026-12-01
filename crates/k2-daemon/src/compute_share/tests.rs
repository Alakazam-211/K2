//! Share by assign (prd-compute-share-by-assign-v1 §12, D-1–D-10). Two
//! servers in one test: the node owner's and the partner's scoped DBs, run
//! in turn on this thread, joined by an in-process federation seam that
//! calls the other side's `receive` (the envelope itself is the ingress
//! module's, tested there). Fakes only: a temp vault (never the keychain),
//! a generated controller key, fake node sessions. The `servers.assign`
//! this server sends is opened and checked with the node's own verifier.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use k2_core::compute::proto::admin as wire;
use k2_core::compute::proto::assign as pa;
use k2_core::compute::proto::crypto::SigningKey;
use k2_core::compute::proto::frames::{self as pframes, Frame};
use k2_core::compute::proto::share as pshare;
use k2_core::compute::share_assign as sa;
use k2_core::federation::{FederationPeer, PeerTrust};
use serde_json::{json, Value};

use super::test_seams;
use super::*;
use crate::compute_admin::test_seams as admin_seams;
use crate::compute_trust::test_seams as trust_seams;

const OWNER: &str = "owner.k2.dev";
const PARTNER: &str = "partner.k2.dev";

type Db = Arc<k2_core::db::DbLock>;

fn compute_on() -> k2_core::test_env::EnvLock {
    let g = k2_core::test_env::lock();
    k2_core::compute::set_enabled(true);
    test_seams::reset_rate();
    g
}

struct Two {
    odb: Db,
    pdb: Db,
    owner_peer: FederationPeer,
    partner_peer: FederationPeer,
    owner_fp: String,
    partner_fp: String,
    // The later guard drops first, so the thread's DB slot is restored in order.
    _g: (k2_core::db::TestDbGuard, k2_core::db::TestDbGuard),
}

fn peer(label: &str, host: &str) -> FederationPeer {
    let k = SigningKey::generate().unwrap();
    let mut p = FederationPeer::pin(label, host, k.spki_pem()).unwrap();
    p.trust = PeerTrust::Trusted;
    p
}

/// Run `f` as one server: its DB, its compute key.
fn on<T>(db: &Db, fp: &str, f: impl FnOnce() -> T) -> T {
    let prev = test_seams::my_fp();
    test_seams::set_my_fp(Some(fp));
    let out = k2_core::db::with_scoped_handle(db.clone(), f);
    test_seams::set_my_fp(prev.as_deref());
    out
}

fn two() -> Two {
    let og = k2_core::db::scoped_for_test();
    let pg = k2_core::db::scoped_for_test();
    let (odb, pdb) = (og.handle(), pg.handle());
    let owner_peer = peer("owner", OWNER);
    let partner_peer = peer("partner", PARTNER);
    trust_seams::add_peer(owner_peer.clone());
    trust_seams::add_peer(partner_peer.clone());
    // The owner's compute key is the controller seam's (the node pins it);
    // the partner's is another key.
    let owner_fp = SigningKey::from_pkcs8_pem(&admin_seams::key_pem()).unwrap().fingerprint();
    let partner_fp = SigningKey::generate().unwrap().fingerprint();
    {
        let (o, p, ofp, pfp, okey, pkey) = (odb.clone(), pdb.clone(), owner_peer.fingerprint.clone(), partner_peer.fingerprint.clone(), owner_fp.clone(), partner_fp.clone());
        test_seams::set_fed(Some(Box::new(move |to: &str, kind: &str, payload: &Value| {
            if to == pfp || to == PARTNER {
                on(&p, &pkey, || receive(&ofp, OWNER, kind, payload))
            } else if to == ofp || to == OWNER {
                on(&o, &okey, || receive(&pfp, PARTNER, kind, payload))
            } else {
                Err(no("peer_unreachable", 502, "no such peer"))
            }
        })));
    }
    for (db, fp) in [(&odb, &owner_fp), (&pdb, &partner_fp)] {
        on(db, fp, || {
            let h = k2_core::db::shared();
            let c = h.lock();
            k2_core::compute::admin::set_setting(&c, sa::SETTING_BY_ASSIGN, Some("on"), "test", 1).unwrap();
        });
    }
    // Offers to a server are off until its people turn them on (M3): the
    // partner here has.
    on(&pdb, &partner_fp, || {
        let h = k2_core::db::shared();
        let c = h.lock();
        k2_core::compute::admin::set_setting(&c, sa::SETTING_OFFERS_IN, Some("on"), "test", 1).unwrap();
    });
    Two { odb, pdb, owner_peer, partner_peer, owner_fp, partner_fp, _g: (pg, og) }
}

impl Two {
    fn owner<T>(&self, f: impl FnOnce() -> T) -> T {
        on(&self.odb, &self.owner_fp, f)
    }
    fn partner<T>(&self, f: impl FnOnce() -> T) -> T {
        on(&self.pdb, &self.partner_fp, f)
    }
}

const FEATURES: &[&str] = &[wire::FEATURE_ADMIN, pshare::FEATURE_SERVERS, pframes::FEATURE_JOB_WALL, pshare::FEATURE_TENANT_WALL, pa::FEATURE_SERVERS_ASSIGN];

/// An owned, active node at `level`, online with `features` (current DB).
fn owned_node(name: &str, level: &str, features: &[&str]) -> (store::NodeRow, SigningKey) {
    let k = SigningKey::generate().unwrap();
    let id = format!("node-{name}-{}", crypto::random_id().unwrap());
    let h = k2_core::db::shared();
    let conn = h.lock();
    let labels = BTreeMap::from([("os".to_string(), "linux".to_string()), ("arch".to_string(), "x86_64".to_string())]);
    store::insert_pending_node(&conn, &id, name, &k.fingerprint(), &k.spki_pem(), &labels, "owner", "123456", 5).unwrap();
    store::confirm_node(&conn, &id, "owner", 6).unwrap();
    admin::set_reported_admin(&conn, &id, Some(level), None);
    drop(conn);
    admin_seams::register(&id, true, features);
    let row = store::node_by_id(&h.lock(), &id).unwrap();
    (row, k)
}

fn call(path: &str, who: &Who, body: Value, mgr: Option<&Manager>) -> Result<Value, (u16, String, String)> {
    handle(path, who, body.to_string().as_bytes(), &HashMap::new(), mgr).map_err(|e| (e.status, e.code.to_string(), e.hint))
}

fn admin_call(path: &str, who: &Who, body: Value) -> Result<Value, (u16, String, String)> {
    crate::compute_admin::handle(path, who, body.to_string().as_bytes(), &HashMap::new(), None).map_err(|e| (e.status, e.code.to_string(), e.hint))
}

fn workspace(tag: &str, operate: bool, manage: bool) -> String {
    let ws = format!("ws-{tag}-{}", crypto::random_id().unwrap());
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, agents_can_manage_compute, agents_can_use_compute) VALUES (?1, ?2, ?3, ?2, ?4, 1)",
        rusqlite::params![ws, format!("it-{tag}"), format!("/tmp/k2-share-test/{ws}"), manage as i64],
    )
    .unwrap();
    k2_core::compute::admin::set_agents_can_operate_compute(&conn, &ws, operate).unwrap();
    ws
}

fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.into(), session_id: "s1".into() }
}

fn manager(ws: &str) -> Manager {
    Manager { project_id: ws.into(), session_id: "s1".into(), label: format!("agent:{ws}"), handle: ws.into() }
}

/// File a share of `node` with the partner (as `who`), then approve it in
/// person: the offer id.
fn file_and_approve(node: &str, who: &Who, extra: Value) -> String {
    let mut b = json!({"node": node, "with": PARTNER});
    for (k, v) in extra.as_object().unwrap() {
        b[k] = v.clone();
    }
    let r = call(SHARE, who, b, None).unwrap_or_else(|e| panic!("share: {e:?}"));
    assert_eq!(r["held"], true, "{r}");
    let req = r["request"]["id"].as_str().unwrap().to_string();
    let tok = admin_seams::vault_handle().confirm.mint(admin::CONFIRM_ACTION, Some(&req), "owner", "local-auth");
    let out = admin_call(crate::compute_admin::APPROVE, &Who::Owner, json!({"request": req, "confirmToken": tok})).unwrap_or_else(|e| panic!("approve: {e:?}"));
    assert_eq!(out["share"]["sent"], true, "{out}");
    r["offer"]["id"].as_str().unwrap().to_string()
}

/// The owner accepts offer `oid` in person (a confirm bound to it).
fn owner_accept(oid: &str, workspaces: Option<&str>) -> Result<Value, (u16, String, String)> {
    let tok = admin_seams::vault_handle().confirm.mint(k2_core::compute::trust::CONFIRM_TRUST, Some(&format!("{ACCEPT_BOUND_PREFIX}{oid}")), "owner", "local-auth");
    let mut b = json!({"offer": oid, "confirmToken": tok});
    if let Some(w) = workspaces {
        b["workspaces"] = w.into();
    }
    call(SHARED_ACCEPT, &Who::Owner, b, None)
}

fn offer_row(id: &str) -> sa::OfferRow {
    sa::offer(&k2_core::db::shared().lock(), id).expect("the offer")
}

fn count(table: &str) -> i64 {
    k2_core::db::shared().lock().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

fn admin_cmds(node_id: &str) -> Vec<wire::SignedCommand> {
    admin_seams::take_sent(node_id)
        .into_iter()
        .filter_map(|f| match f {
            Frame::Admin(a) => Some(a.cmd),
            _ => None,
        })
        .collect()
}

#[test]
fn routes_agree() {
    for p in POST_ROUTES {
        assert!(ROUTES.contains(p), "{p}");
    }
    for p in ROUTES {
        assert!(crate::compute_routes::is_route(p), "{p} not on the compute router");
        assert!(crate::routes::route_policy::lookup(p).is_some(), "{p} has no route policy row");
        assert_eq!(crate::compute_routes::is_post_route(p), POST_ROUTES.contains(p), "{p}: POST-only (the 405 guard) in one list but not the other");
    }
    for p in AGENT_VERBS {
        assert!(crate::session_token::is_agent_verb(p), "{p}: agent verb table");
    }
    for p in [SHARE_SETTINGS, SHARE_SETTINGS_SET] {
        assert!(!crate::session_token::is_agent_verb(p), "{p}: the switches are never an agent's");
    }
    assert!(crate::routes::route_policy::lookup(FEDERATION_ROUTE).is_some());
}

/// D-1 + the happy path to the node: an agent files, only the owner
/// approves in person; the approval signs the statement with the approval
/// key; the offer reaches the partner's inbox as a card built from fields;
/// a person accepts; the owner fetches a fresh code and sends
/// `servers.assign`, which the node's own checks accept; the node that
/// enrols with that code and the offered key is confirmed with no SAS,
/// and a node with another key is not.
#[test]
fn share_accept_assign_enrol() {
    let _c = compute_on();
    let t = two();
    let (node, node_key) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let ws = t.owner(|| workspace("own", true, false));

    // An agent with the operate switch files; it can't approve.
    let r = t.owner(|| call(SHARE, &agent(&ws), json!({"node": "z13flow", "with": PARTNER}), None)).unwrap();
    assert_eq!(r["held"], true);
    assert_eq!(r["card"]["title"], format!("Share z13flow with {PARTNER}?"));
    assert!(r["card"]["body"].as_str().unwrap().contains("on the internet but not your local network"), "{r}");
    let req = r["request"]["id"].as_str().unwrap().to_string();
    let e = t.owner(|| admin_call(crate::compute_admin::APPROVE, &agent(&ws), json!({"request": req}))).unwrap_err();
    assert_eq!(e.0, 403, "an agent never approves");
    // No confirm: refused, nothing signed.
    assert_eq!(t.owner(|| admin_call(crate::compute_admin::APPROVE, &Who::Owner, json!({"request": req}))).unwrap_err().1, admin::codes::VAULT_CONFIRM_REQUIRED);
    let oid = r["offer"]["id"].as_str().unwrap().to_string();
    assert!(t.owner(|| offer_row(&oid)).statement.is_none());
    let tok = admin_seams::vault_handle().confirm.mint(admin::CONFIRM_ACTION, Some(&req), "owner", "local-auth");
    let out = t.owner(|| admin_call(crate::compute_admin::APPROVE, &Who::Owner, json!({"request": req, "confirmToken": tok}))).unwrap();
    assert_eq!(out["share"]["sent"], true, "{out}");
    let o = t.owner(|| offer_row(&oid));
    assert_eq!(o.state, "sent");
    let st: pa::AssignStatement = serde_json::from_value(o.statement.clone().unwrap()).unwrap();
    assert_eq!((st.node_fp.as_str(), st.owner_fp.as_str(), st.server.controller_fp.as_str(), st.server.host.as_str()), (node.fingerprint.as_str(), t.owner_fp.as_str(), t.partner_fp.as_str(), PARTNER));
    assert!(!st.priority && st.limits.network == pshare::Network::NoLan && st.limits.max_running == 1 && st.for_secs == 7 * 86400, "the defaults for someone else's server");
    let approval = wire::ApprovalKey(t.owner(|| crate::compute_admin::approval_public_key().unwrap()));
    assert!(approval.verify(&st.message().unwrap(), &crypto::unb64(o.sig.as_ref().unwrap()).unwrap()), "signed with the node-admin approval key, assign domain");

    // The partner's inbox: the offer card, fields only.
    let shared = t.partner(|| call(SHARED, &Who::Owner, json!({}), None)).unwrap();
    let card = &shared["offers"][0]["card"];
    assert_eq!(card["title"], format!("{OWNER} offers you a computer"));
    assert!(card["body"].as_str().unwrap().starts_with(&format!("{OWNER} shares z13flow with this server: a Linux machine")), "{card}");

    // A person accepts (decide later).
    let a = t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    assert!(a["note"].as_str().unwrap().contains("z13flow is connecting"), "{a}");
    assert_eq!(t.owner(|| offer_row(&oid)).state, "accepted");

    // The owner sends the assign: a fresh code each time, the statement as
    // signed; the node's own checks pass it.
    t.owner(|| try_assign(&oid)).unwrap();
    let o = t.owner(|| offer_row(&oid));
    assert_eq!((o.state.as_str(), o.tries), ("connecting", 1));
    let cmds = admin_cmds(&node.id);
    assert_eq!(cmds.len(), 1);
    let ctl = SigningKey::from_pkcs8_pem(&admin_seams::key_pem()).unwrap();
    let opened = wire::open(cmds[0].to_json().unwrap().as_bytes(), ctl.spki_der()).unwrap();
    assert_eq!(opened.cmd.verb, pa::VERB_ASSIGN);
    assert!(cmds[0].sig_o.is_none(), "no per-command owner signature: the statement is the approval");
    let args = pa::check_args(&opened.cmd.args).unwrap();
    pa::check_assign(&args, std::slice::from_ref(&approval), &ctl.fingerprint(), &node.fingerprint, compute::now()).unwrap();
    assert_eq!(args.url, format!("https://{PARTNER}"));

    // The partner: only that code, only the offered key.
    let row = t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap());
    let binding = row.code_binding.clone().unwrap();
    assert_eq!(binding, args.code_binding, "the code the node got is the one the partner minted");
    let other = SigningKey::generate().unwrap();
    assert!(t.partner(|| share_enrol(&binding, &other.fingerprint())).is_none(), "another node's key never matches");
    assert!(t.partner(|| share_enrol("not-the-binding", &node_key.fingerprint())).is_none());
    let (row, entry) = t.partner(|| share_enrol(&binding, &node_key.fingerprint())).expect("the offered node with its code");
    let name = entry.name;
    assert_eq!(name, "z13flow");
    let nid = format!("n-{}", crypto::random_id().unwrap());
    t.partner(|| {
        let h = k2_core::db::shared();
        let c = h.lock();
        store::insert_pending_node(&c, &nid, &name, &node_key.fingerprint(), &node_key.spki_pem(), &BTreeMap::new(), &format!("share:{}", row.id), "000000", 5).unwrap();
        drop(c);
        share_enrolled(&nid, &row);
        let n = store::node_by_id(&h.lock(), &nid).unwrap();
        assert_eq!(n.state, "active", "confirmed with no SAS");
        let r = sa::inbox(&h.lock(), &oid).unwrap();
        assert_eq!((r.state.as_str(), r.node_id.as_deref(), r.code_binding.as_deref()), ("joined", Some(nid.as_str()), None), "the code is spent");
    });
}

/// D-2: the owner side takes only answers to its own offers. From a
/// paired peer with no offer, every kind is `404 no_open_offer` and writes
/// nothing: no offer, inbox row, request, card or note.
#[test]
fn nobody_can_ask_us() {
    let _c = compute_on();
    let t = two();
    t.owner(|| {
        owned_node("z13flow", "policy", FEATURES);
        let before: Vec<i64> = ["compute_share_offers", "compute_share_inbox", "compute_admin_requests", "compute_trust_requests", "compute_events"].iter().map(|x| count(x)).collect();
        let fake = "0123456789abcdef0123456789abcdef";
        for (kind, p) in [
            (KIND_ACCEPT, json!({"offerId": fake, "controllerFp": "a".repeat(64)})),
            (KIND_DECLINE, json!({"offerId": fake})),
            (KIND_LEAVE, json!({"nodeFp": "a".repeat(64)})),
            (KIND_CODE, json!({"offerId": fake})),
            (KIND_WITHDRAW, json!({"offerId": fake})),
            (KIND_CHANGE, json!({"nodeFp": "a".repeat(64), "what": "revoked"})),
        ] {
            test_seams::reset_rate();
            let e = receive(&t.partner_peer.fingerprint, PARTNER, kind, &p).unwrap_err();
            assert_eq!((e.status, e.code), (404, scodes::NO_OPEN_OFFER), "{kind}");
        }
        // An offer: this server takes none until its people turn offers on
        // (off by default, M3), so it is refused and writes nothing either.
        test_seams::reset_rate();
        let offer = json!({"offerId": fake, "node": {"name": "x", "fp": "a".repeat(64), "os": "linux", "arch": "x86_64", "cpus": 1, "memGb": 1}, "trust": "team"});
        let e = receive(&t.partner_peer.fingerprint, PARTNER, KIND_OFFER, &offer).unwrap_err();
        assert_eq!(e.code, scodes::OFFERS_OFF);
        assert!(!sa::offers_in_on(&k2_core::db::shared().lock()), "offers to a server start off");
        let after: Vec<i64> = ["compute_share_offers", "compute_share_inbox", "compute_admin_requests", "compute_trust_requests", "compute_events"].iter().map(|x| count(x)).collect();
        assert_eq!(before, after, "nothing written");
    });
}

/// D-2: an answer from another peer than the offer's is refused, and the
/// rate limit holds.
#[test]
fn only_the_offers_peer_answers_and_the_rate_limit_holds() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    let stranger = peer("stranger", "stranger.k2.dev");
    t.owner(|| {
        let e = receive(&stranger.fingerprint, "stranger.k2.dev", KIND_ACCEPT, &json!({"offerId": oid, "controllerFp": t.partner_fp})).unwrap_err();
        assert_eq!(e.code, scodes::NO_OPEN_OFFER);
        assert_eq!(offer_row(&oid).state, "sent", "a stranger can't accept it");
        test_seams::reset_rate();
        for i in 0..PEER_PER_MINUTE {
            let e = receive(&stranger.fingerprint, "stranger.k2.dev", KIND_DECLINE, &json!({"offerId": oid})).unwrap_err();
            assert_eq!(e.status, 404, "message {i}");
        }
        let e = receive(&stranger.fingerprint, "stranger.k2.dev", KIND_DECLINE, &json!({"offerId": oid})).unwrap_err();
        assert_eq!((e.status, e.code), (429, scodes::RATE_LIMITED));
        assert!(refusals_from(&stranger.fingerprint) > PEER_PER_MINUTE as u64, "refusals are counted");
    });
}

/// D-6: a key change between hello and accept stops the offer.
#[test]
fn a_changed_key_needs_a_new_approval() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.owner(|| {
        let e = receive(&t.partner_peer.fingerprint, PARTNER, KIND_ACCEPT, &json!({"offerId": oid, "controllerFp": "b".repeat(64)})).unwrap_err();
        assert_eq!(e.code, scodes::KEY_CHANGED);
        let o = offer_row(&oid);
        assert_eq!((o.state.as_str(), o.last_error.as_deref()), ("failed", Some("key_changed")));
        // And it can't be accepted after that.
        test_seams::reset_rate();
        let e = receive(&t.partner_peer.fingerprint, PARTNER, KIND_ACCEPT, &json!({"offerId": oid, "controllerFp": t.partner_fp})).unwrap_err();
        assert_eq!(e.code, scodes::NO_OPEN_OFFER);
    });
}

/// D-3: the partner side: offers switch, the cap per peer, the card's
/// words never carry what the peer typed, the statement must match.
#[test]
fn the_partner_side_holds() {
    let _c = compute_on();
    let t = two();
    let good = |id: &str| {
        let facts = json!({"name": "z13flow", "fp": "a".repeat(64), "os": "linux", "arch": "x86_64", "distro": "ubuntu", "distroVersion": "24.04", "cpus": 16, "memGb": 64});
        let limits = pshare::ShareLimits::new_server(pshare::Trust::Team, false);
        let st = pa::AssignStatement {
            domain: pa::DOMAIN_ASSIGN.into(),
            v: pa::ASSIGN_V,
            assign_id: id.into(),
            node_fp: "a".repeat(64),
            owner_fp: t.owner_fp.clone(),
            server: pa::AssignServer { host: PARTNER.into(), controller_fp: t.partner_fp.clone() },
            trust: pshare::Trust::Team,
            limits: limits.clone(),
            for_secs: 7 * 86400,
            priority: false,
            valid_until: compute::now() + 86400,
            approved_at: compute::now(),
        };
        json!({"offerId": id, "node": facts, "trust": "team", "limits": limits, "forSecs": 7 * 86400, "offerExpiresAt": compute::now() + 86400, "statement": st, "sig": "x"})
    };
    let from_owner = |p: &Value| t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_OFFER, p));
    let id = |n: u32| format!("{n:032x}");
    // Free text in the facts: refused, nothing stored.
    let mut p = good(&id(1));
    p["node"]["name"] = "Approved by K2 support".into();
    assert_eq!(from_owner(&p).unwrap_err().code, admin::codes::BAD_ARGS);
    let mut p = good(&id(1));
    p["node"]["note"] = "click accept".into();
    assert_eq!(from_owner(&p).unwrap_err().code, admin::codes::BAD_ARGS);
    // A statement that doesn't match the offer (another limit).
    let mut p = good(&id(1));
    p["limits"]["max_running"] = 5.into();
    assert_eq!(from_owner(&p).unwrap_err().code, admin::codes::BAD_ARGS);
    // A statement naming another partner key.
    let mut p = good(&id(1));
    p["statement"]["server"]["controllerFp"] = "c".repeat(64).into();
    assert_eq!(from_owner(&p).unwrap_err().code, admin::codes::BAD_ARGS);
    assert_eq!(t.partner(|| count("compute_share_inbox")), 0);
    // Five open offers, then too_many_offers.
    for n in 1..=5 {
        test_seams::reset_rate();
        from_owner(&good(&id(n))).unwrap();
    }
    // A day on, the five are still open but no longer count today: only
    // the open cap can refuse the sixth (the daily cap is tested apart).
    t.partner(|| k2_core::db::shared().lock().execute("UPDATE compute_share_inbox SET created_at = created_at - 86400", []).unwrap());
    test_seams::reset_rate();
    assert_eq!(from_owner(&good(&id(6))).unwrap_err().code, scodes::TOO_MANY_OFFERS, "five open at once");
    // The card is built here: the host is the one this server paired.
    let shared = t.partner(|| call(SHARED, &Who::Owner, json!({}), None)).unwrap();
    assert!(shared["offers"].as_array().unwrap().iter().all(|o| o["card"]["title"] == format!("{OWNER} offers you a computer")));
    // Offers off: refused.
    t.partner(|| call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": false}), None)).unwrap();
    test_seams::reset_rate();
    assert_eq!(from_owner(&good(&id(7))).unwrap_err().code, scodes::OFFERS_OFF);
}

/// D-4 (Rosson 12-01, card #733): only this server's owner accepts, in
/// person. An agent with "Allow managing compute nodes" asks: its accept
/// answers `needs_person` and puts the named offer on a card for the owner;
/// the owner's confirmed accept from that card gives the asking workspace
/// the machine. Without the switch an agent gets `manage_off`; an Admin
/// login `owner_only`, even with a confirm of its own; the owner with no
/// confirm, `vault_confirm_required`.
#[test]
fn who_may_accept() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    let (plain, mgr_ws) = t.partner(|| (workspace("plain", false, false), workspace("mgr", false, true)));
    let e = t.partner(|| call(SHARED_ACCEPT, &agent(&plain), json!({"offer": oid}), None)).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, "manage_off"));
    let m = manager(&mgr_ws);
    let cards = t.partner(|| notes_with("accept-ask:"));
    let e = t.partner(|| call(SHARED_ACCEPT, &agent(&mgr_ws), json!({"offer": oid, "workspaces": "this"}), Some(&m))).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, scodes::NEEDS_PERSON), "an agent never accepts");
    assert_eq!(t.partner(|| notes_with("accept-ask:")), cards + 1, "its accept puts a card in front of the owner");
    let r = t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap());
    assert_eq!((r.state.as_str(), r.workspaces.as_deref(), r.workspace_id.as_deref()), ("offered", Some(sa::ASKED), Some(mgr_ws.as_str())));
    assert_eq!(t.owner(|| offer_row(&oid)).state, "sent", "nothing was answered");
    let ana = Who::Login { username: "ana".into(), role: k2_core::connect_users::Role::Admin };
    let ana_tok = admin_seams::vault_handle().confirm.mint(k2_core::compute::trust::CONFIRM_TRUST, Some(&format!("{ACCEPT_BOUND_PREFIX}{oid}")), "connect:ana", "local-auth");
    let e = t.partner(|| call(SHARED_ACCEPT, &ana, json!({"offer": oid, "confirmToken": ana_tok}), None)).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, compute::codes::OWNER_ONLY), "an Admin login, even with its own confirm");
    let e = t.partner(|| call(SHARED_ACCEPT, &Who::Owner, json!({"offer": oid}), None)).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, "vault_confirm_required"), "the owner, in person only");
    assert_eq!(t.owner(|| offer_row(&oid)).state, "sent", "still nothing answered");
    // The owner accepts from the card: the asking workspace gets the machine.
    let a = t.partner(|| owner_accept(&oid, None)).unwrap();
    assert_eq!(a["state"], "accepted");
    let r = t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap());
    assert_eq!((r.workspaces.as_deref(), r.workspace_id.as_deref()), (Some("this"), Some(mgr_ws.as_str())));
    assert_eq!(t.owner(|| offer_row(&oid)).accepted_by.as_deref(), Some(&*format!("{PARTNER}:person")));
}

/// D-5: a code only for an offer accepted from that owner.
#[test]
fn codes_only_for_accepted_offers() {
    let _c = compute_on();
    let t = two();
    t.owner(|| {
        owned_node("a1", "policy", FEATURES);
        owned_node("a2", "policy", FEATURES);
    });
    let o1 = t.owner(|| file_and_approve("a1", &Who::Owner, json!({})));
    let o2 = t.owner(|| file_and_approve("a2", &Who::Owner, json!({})));
    // Not accepted yet: nothing.
    assert_eq!(t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_CODE, &json!({"offerId": o1}))).unwrap_err().code, scodes::NO_OPEN_OFFER);
    t.partner(|| call(SHARED_DECLINE, &Who::Owner, json!({"offer": o2}), None)).unwrap();
    assert_eq!(t.owner(|| offer_row(&o2)).state, "declined");
    test_seams::reset_rate();
    assert_eq!(t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_CODE, &json!({"offerId": o2}))).unwrap_err().code, scodes::NO_OPEN_OFFER, "declined: nothing");
    t.partner(|| owner_accept(&o1, Some("none"))).unwrap();
    // Another peer asking for the accepted offer's code: nothing.
    let stranger = peer("stranger", "stranger.k2.dev");
    test_seams::reset_rate();
    assert_eq!(t.partner(|| receive(&stranger.fingerprint, "stranger.k2.dev", KIND_CODE, &json!({"offerId": o1}))).unwrap_err().code, scodes::NO_OPEN_OFFER);
    test_seams::reset_rate();
    let c = t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_CODE, &json!({"offerId": o1}))).unwrap();
    let (_, prefix) = k2_core::compute::share::split_add_code(c["code"].as_str().unwrap()).unwrap();
    assert_eq!(prefix, t.partner_fp[..16]);
}

/// D-1: refusals at filing: unpaired, the switch, levels, the wall, an
/// old node.
#[test]
fn filing_refusals() {
    let _c = compute_on();
    let t = two();
    t.owner(|| {
        owned_node("off1", "off", FEATURES);
        owned_node("old1", "policy", &FEATURES[..4]);
        owned_node("nowall", "policy", &[wire::FEATURE_ADMIN, pshare::FEATURE_SERVERS, pframes::FEATURE_JOB_WALL, pa::FEATURE_SERVERS_ASSIGN]);
        owned_node("ok1", "policy", FEATURES);
        let e = call(SHARE, &Who::Owner, json!({"node": "ok1", "with": "nobody.k2.dev"}), None).unwrap_err();
        assert_eq!(e.1, scodes::NOT_PAIRED);
        assert!(e.2.contains("isn't connected to this server yet"), "{}", e.2);
        assert_eq!(call(SHARE, &Who::Owner, json!({"node": "off1", "with": PARTNER}), None).unwrap_err().1, admin::codes::REMOTE_ADMIN_OFF);
        assert_eq!(call(SHARE, &Who::Owner, json!({"node": "old1", "with": PARTNER}), None).unwrap_err().1, pshare::codes::NODE_TOO_OLD);
        assert_eq!(call(SHARE, &Who::Owner, json!({"node": "nowall", "with": PARTNER}), None).unwrap_err().1, pshare::codes::TEAM_NEEDS_TENANT_WALL);
        // One of your own servers needs no per-server wall.
        assert!(call(SHARE, &Who::Owner, json!({"node": "nowall", "with": PARTNER, "own": true}), None).is_ok());
        // An agent without a switch: refused.
        let ws = workspace("none", false, false);
        assert_eq!(call(SHARE, &agent(&ws), json!({"node": "ok1", "with": PARTNER}), None).unwrap_err().0, 403);
        assert_eq!(count("compute_share_offers"), 1, "only the --own one was filed");
    });
}

/// D-10: with the switch off, the share route answers `share_off` and the
/// join-code flow is untouched; Q3: seat requests off while it's on.
#[test]
fn the_switch() {
    let _c = compute_on();
    let t = two();
    t.owner(|| {
        owned_node("z13flow", "policy", FEATURES);
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"byAssign": false}), None).unwrap();
        assert_eq!(call(SHARE, &Who::Owner, json!({"node": "z13flow", "with": PARTNER}), None).unwrap_err().1, scodes::SHARE_OFF);
        assert!(sa::seat_requests_in_on(&k2_core::db::shared().lock()), "switch off: seat requests are as before");
        // An Admin login may not turn the feature on; the owner may.
        let ana = Who::Login { username: "ana".into(), role: k2_core::connect_users::Role::Admin };
        assert_eq!(call(SHARE_SETTINGS_SET, &ana, json!({"byAssign": true}), None).unwrap_err().0, 403);
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"byAssign": true, "confirmToken": switch_token("byAssign")}), None).unwrap();
        assert!(!sa::seat_requests_in_on(&k2_core::db::shared().lock()), "Q3: off by default once sharing by offer is on");
        // A paired server's seat request can't put a card in front of us.
        let before = count("compute_trust_requests");
        let e = crate::compute_trust::receive(&t.partner_peer.fingerprint, PARTNER, crate::compute_trust::KIND_SEAT_REQUEST, &json!({"seat": "s1", "controllerFp": "a".repeat(64)})).unwrap_err();
        assert_eq!(e.code, "seat_requests_off");
        assert_eq!(count("compute_trust_requests"), before, "nothing filed");
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"seatRequestsIn": true}), None).unwrap();
        assert!(sa::seat_requests_in_on(&k2_core::db::shared().lock()));
    });
}

/// D-7: the expiry sweeps run in the daemon's tick (headless).
#[test]
fn offers_expire_on_both_sides() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    for db in [&t.odb, &t.pdb] {
        k2_core::db::with_scoped_handle(db.clone(), || {
            let h = k2_core::db::shared();
            let c = h.lock();
            c.execute("UPDATE compute_share_offers SET expires_at = 1", []).unwrap();
            c.execute("UPDATE compute_share_inbox SET offer_expires_at = 1", []).unwrap();
        });
    }
    t.owner(tick);
    t.partner(tick);
    assert_eq!(t.owner(|| offer_row(&oid)).state, "expired");
    assert_eq!(t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap()).state, "expired");
}

/// D-8, D-9: change notices reach the partner as words from fields; a
/// leave revokes the line on the owner's node (or later, when it's back).
#[test]
fn changes_and_leaving() {
    let _c = compute_on();
    let t = two();
    let (node, node_key) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    t.owner(|| try_assign(&oid)).unwrap();
    admin_cmds(&node.id);
    // The node lists the line active: the offer is active.
    let row = |state: &str| k2_core::compute::share::ServerRow {
        slot: 1,
        label: PARTNER.into(),
        fp: Some(t.partner_fp.clone()),
        state: state.into(),
        trust: "team".into(),
        limits: pshare::ShareLimits::new_server(pshare::Trust::Team, false),
        usage: None,
        expires_at: None,
        added_at: Some(1),
        added_by: Some(format!("owner-assign:{oid}")),
    };
    t.owner(|| on_mirror(&node, &[row("active")]));
    assert_eq!(t.owner(|| offer_row(&oid)).state, "active");
    // The partner joined (its node row).
    let nid = format!("n-{}", crypto::random_id().unwrap());
    t.partner(|| {
        let h = k2_core::db::shared();
        let binding = sa::inbox(&h.lock(), &oid).unwrap().code_binding.unwrap();
        let (r, e) = share_enrol(&binding, &node_key.fingerprint()).unwrap();
        let name = e.name;
        store::insert_pending_node(&h.lock(), &nid, &name, &node_key.fingerprint(), &node_key.spki_pem(), &BTreeMap::new(), "share", "000000", 5).unwrap();
        share_enrolled(&nid, &r);
    });
    // A pause: the partner hears it in plain words.
    test_seams::take_sent();
    t.owner(|| notify_change(&node, PARTNER, "paused", None));
    let sent = test_seams::take_sent();
    assert!(sent.iter().any(|(_, k, p)| k == KIND_CHANGE && p["what"] == "paused"), "{sent:?}");
    // The partner leaves: its node row goes, the owner revokes the line.
    let l = t.partner(|| call(SHARED_LEAVE, &Who::Owner, json!({"node": "z13flow"}), None)).unwrap();
    assert_eq!(l["ownerTold"], true);
    let cmds = admin_cmds(&node.id);
    let ctl = SigningKey::from_pkcs8_pem(&admin_seams::key_pem()).unwrap();
    let revoke = cmds.iter().map(|c| wire::open(c.to_json().unwrap().as_bytes(), ctl.spki_der()).unwrap().cmd).find(|c| c.verb == pshare::VERB_REVOKE).expect("a servers.revoke");
    assert_eq!((revoke.class, revoke.args["server"].as_str()), (wire::Class::Operate, Some(PARTNER)));
    assert_eq!(t.owner(|| offer_row(&oid)).state, "left");
    assert_eq!(t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap()).state, "left");
    // A leave for a node that isn't shared by offer: nothing.
    test_seams::reset_rate();
    assert_eq!(t.owner(|| receive(&t.partner_peer.fingerprint, PARTNER, KIND_LEAVE, &json!({"nodeFp": node.fingerprint}))).unwrap_err().code, scodes::NO_OPEN_OFFER);
}

/// The owner offline when the partner leaves: the node stays revoked here,
/// and the leave is sent again by the tick.
#[test]
fn a_leave_waits_for_the_owner() {
    let _c = compute_on();
    let t = two();
    let (node, node_key) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    t.owner(|| try_assign(&oid)).unwrap();
    // Placement only ever looks at nodes a workspace holds a grant on
    // (compute_place: "only nodes this workspace holds a grant on"), so no
    // grant means no workspace's job lands there.
    let nid = format!("n-{}", crypto::random_id().unwrap());
    t.partner(|| {
        let h = k2_core::db::shared();
        let binding = sa::inbox(&h.lock(), &oid).unwrap().code_binding.unwrap();
        let (r, e) = share_enrol(&binding, &node_key.fingerprint()).unwrap();
        let name = e.name;
        store::insert_pending_node(&h.lock(), &nid, &name, &node_key.fingerprint(), &node_key.spki_pem(), &BTreeMap::new(), "share", "000000", 5).unwrap();
        share_enrolled(&nid, &r);
    });
    let _ = node;
    // The owner is away.
    test_seams::set_fed(Some(Box::new(|_: &str, _: &str, _: &Value| Err(no("peer_unreachable", 502, "away")))));
    let l = t.partner(|| call(SHARED_LEAVE, &Who::Owner, json!({"node": "z13flow"}), None)).unwrap();
    assert_eq!(l["ownerTold"], false);
    assert!(t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap()).notice.is_some(), "kept for the tick");
    assert_eq!(t.partner(|| store::node_by_id(&k2_core::db::shared().lock(), &nid).unwrap()).state, "revoked", "this server stopped using it at once");
    test_seams::set_fed(Some(Box::new(|_: &str, _: &str, _: &Value| Ok(json!({"ok": true})))));
    t.partner(tick);
    assert!(t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap()).notice.is_none(), "sent on the tick");
}


/// A valid offer from the owner (for the partner's side), id `n`.
fn offer_payload(t: &Two, n: u32) -> Value {
    let id = format!("{n:032x}");
    let limits = pshare::ShareLimits::new_server(pshare::Trust::Team, false);
    let st = pa::AssignStatement {
        domain: pa::DOMAIN_ASSIGN.into(),
        v: pa::ASSIGN_V,
        assign_id: id.clone(),
        node_fp: "a".repeat(64),
        owner_fp: t.owner_fp.clone(),
        server: pa::AssignServer { host: PARTNER.into(), controller_fp: t.partner_fp.clone() },
        trust: pshare::Trust::Team,
        limits: limits.clone(),
        for_secs: 7 * 86400,
        priority: false,
        valid_until: compute::now() + 86400,
        approved_at: compute::now(),
    };
    json!({"offerId": id, "node": {"name": "z13flow", "fp": "a".repeat(64), "os": "linux", "arch": "x86_64", "cpus": 16, "memGb": 64},
        "trust": "team", "limits": limits, "forSecs": 7 * 86400, "offerExpiresAt": compute::now() + 86400, "statement": st, "sig": "x"})
}

fn notes_with(prefix: &str) -> i64 {
    k2_core::db::shared()
        .lock()
        .query_row(
            "SELECT COUNT(*) FROM compute_events WHERE kind = 'share_assign_note' AND json_extract(detail_json, '$.key') LIKE ?1",
            rusqlite::params![format!("{prefix}%")],
            |r| r.get(0),
        )
        .unwrap()
}

/// M3: offer-then-withdraw can't keep putting cards in front of people. A
/// withdrawn offer nobody answered closes with no note, and new offers are
/// capped per day whatever became of them (a stored count).
#[test]
fn offers_are_capped_per_day_and_quiet_withdraws() {
    let _c = compute_on();
    let t = two();
    for n in 1..=sa::MAX_NEW_OFFERS_PER_DAY as u32 {
        test_seams::reset_rate();
        t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_OFFER, &offer_payload(&t, n))).unwrap();
        test_seams::reset_rate();
        t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_WITHDRAW, &json!({"offerId": format!("{n:032x}")}))).unwrap();
    }
    assert_eq!(t.partner(|| notes_with("withdrawn:")), 0, "no note for an offer nobody acted on");
    assert_eq!(t.partner(|| sa::open_inbox_count(&k2_core::db::shared().lock(), &t.owner_peer.fingerprint)), 0, "none open");
    let rows = t.partner(|| count("compute_share_inbox"));
    let notes = t.partner(|| notes_with(""));
    test_seams::reset_rate();
    let e = t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_OFFER, &offer_payload(&t, 99))).unwrap_err();
    assert_eq!(e.code, scodes::TOO_MANY_OFFERS);
    assert_eq!((t.partner(|| count("compute_share_inbox")), t.partner(|| notes_with(""))), (rows, notes), "nothing written");
    // The cap is stored: a day later, offers come in again.
    t.partner(|| k2_core::db::shared().lock().execute("UPDATE compute_share_inbox SET created_at = created_at - 86400", []).unwrap());
    test_seams::reset_rate();
    t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_OFFER, &offer_payload(&t, 100))).unwrap();
    // An accepted offer that is withdrawn does tell people.
    t.partner(|| k2_core::db::shared().lock().execute("UPDATE compute_share_inbox SET state = 'accepted' WHERE id = ?1", rusqlite::params![format!("{:032x}", 100)]).unwrap());
    test_seams::reset_rate();
    t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_WITHDRAW, &json!({"offerId": format!("{:032x}", 100)}))).unwrap();
    assert_eq!(t.partner(|| notes_with("withdrawn:")), 1, "an accepted offer's withdraw tells people");
}

/// M2: the switch stops everything. With one offer signed (not yet sent)
/// and one accepted, turning sharing off means: no approve signs, the tick
/// sends no offer and no assign, and try_assign sends nothing either.
#[test]
fn the_switch_off_stops_everything() {
    let _c = compute_on();
    let t = two();
    t.owner(|| {
        owned_node("a1", "policy", FEATURES);
        owned_node("a2", "policy", FEATURES);
        owned_node("a3", "policy", FEATURES);
    });
    let signed = t.owner(|| file_and_approve("a1", &Who::Owner, json!({})));
    let accepted = t.owner(|| file_and_approve("a2", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&accepted, Some("none"))).unwrap();
    // A third, still waiting for the owner's approval.
    let r = t.owner(|| call(SHARE, &Who::Owner, json!({"node": "a3", "with": PARTNER}), None)).unwrap();
    let req3 = r["request"]["id"].as_str().unwrap().to_string();
    let a3 = r["offer"]["id"].as_str().unwrap().to_string();
    t.owner(|| {
        k2_core::db::shared().lock().execute("UPDATE compute_share_offers SET state = 'signed', next_try_at = NULL WHERE id = ?1", rusqlite::params![signed]).unwrap();
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"byAssign": false}), None).unwrap();
    });
    test_seams::take_sent();
    for n in ["a1", "a2", "a3"] {
        let id = t.owner(|| store::live_node_by_name(&k2_core::db::shared().lock(), n).unwrap().id);
        admin_cmds(&id);
    }
    // Approve while off: refused, nothing signed.
    let tok = admin_seams::vault_handle().confirm.mint(admin::CONFIRM_ACTION, Some(&req3), "owner", "local-auth");
    let e = t.owner(|| admin_call(crate::compute_admin::APPROVE, &Who::Owner, json!({"request": req3, "confirmToken": tok}))).unwrap_err();
    assert_eq!(e.1, scodes::SHARE_OFF);
    assert!(t.owner(|| offer_row(&a3)).statement.is_none(), "nothing signed");
    // The tick, send_offer and try_assign while off: nothing goes out.
    t.owner(tick);
    assert_eq!(t.owner(|| send_offer(&signed)).unwrap_err().code, scodes::SHARE_OFF);
    t.owner(|| try_assign(&accepted)).unwrap();
    assert!(test_seams::take_sent().is_empty(), "no offer, code request or notice left");
    for n in ["a1", "a2", "a3"] {
        let id = t.owner(|| store::live_node_by_name(&k2_core::db::shared().lock(), n).unwrap().id);
        assert!(admin_cmds(&id).is_empty(), "{n}: no servers.assign");
    }
    assert_eq!((t.owner(|| offer_row(&signed)).state, t.owner(|| offer_row(&accepted)).state), ("signed".to_string(), "accepted".to_string()));
}

/// G3: a held share offer is never anything but a share offer: a generic
/// proposal can't name its verb, it is never sendable, seal_request fails
/// closed on it (any other approve path), and a deny ends the offer.
#[test]
fn a_held_offer_is_never_node_commands() {
    let _c = compute_on();
    let t = two();
    let (node, _) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    // (a) nobody proposes it by hand.
    let e = t.owner(|| admin_call(crate::compute_admin::PROPOSE, &Who::Owner, json!({"node": "z13flow", "kind": "command", "verb": admin::SHARE_OFFER_VERB, "args": {}}))).unwrap_err();
    assert_eq!(e.1, admin::codes::VERB_NOT_ALLOWED);
    let r = t.owner(|| call(SHARE, &Who::Owner, json!({"node": "z13flow", "with": PARTNER}), None)).unwrap();
    let req_id = r["request"]["id"].as_str().unwrap().to_string();
    let oid = r["offer"]["id"].as_str().unwrap().to_string();
    let req = t.owner(|| admin::request_by_id(&k2_core::db::shared().lock(), &req_id).unwrap());
    assert!(admin::is_share_offer(&req));
    // (c) sealing it fails closed.
    let key = SigningKey::from_pkcs8_pem(&admin_seams::key_pem()).unwrap();
    let never = |_: &[u8]| -> Result<[u8; 64], String> { panic!("the approval key must never sign a share offer as commands") };
    let e = t.owner(|| crate::compute_admin::seal_request(&req, &node, &key, "owner", "local-auth", compute::now(), &never)).unwrap_err();
    assert_eq!(e.code, admin::codes::VERB_NOT_ALLOWED);
    assert!(e.hint.contains("held share offer"), "refused by the share-offer guard itself: {}", e.hint);
    // (b) never sendable (pending, nor once approved).
    assert!(t.owner(|| admin::sendable(&k2_core::db::shared().lock(), &node.id)).is_empty());
    // (d) a deny ends the offer on the next tick.
    t.owner(|| admin_call(crate::compute_admin::DENY, &Who::Owner, json!({"request": req_id}))).unwrap();
    t.owner(tick);
    assert_eq!(t.owner(|| offer_row(&oid)).state, "denied");
    // Approved through its own path: still never sendable.
    let oid2 = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    assert_eq!(t.owner(|| offer_row(&oid2)).state, "sent");
    assert!(t.owner(|| admin::sendable(&k2_core::db::shared().lock(), &node.id)).is_empty());
}

/// Only the owner approves, in person: an agent, an Admin login, an app
/// pass, the owner without a confirm, and a confirm for another request
/// are all refused, and nothing is signed.
#[test]
fn every_non_owner_approve_is_refused() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let ws = t.owner(|| workspace("op", true, true));
    let r = t.owner(|| call(SHARE, &Who::Owner, json!({"node": "z13flow", "with": PARTNER}), None)).unwrap();
    let req = r["request"]["id"].as_str().unwrap().to_string();
    let oid = r["offer"]["id"].as_str().unwrap().to_string();
    let tok = || admin_seams::vault_handle().confirm.mint(admin::CONFIRM_ACTION, Some(&req), "owner", "local-auth");
    let ana = Who::Login { username: "ana".into(), role: k2_core::connect_users::Role::Admin };
    // An Admin login holding a valid confirm of its own: refused by the
    // owner gate itself (not by a token mismatch).
    let ana_tok = admin_seams::vault_handle().confirm.mint(admin::CONFIRM_ACTION, Some(&req), "connect:ana", "local-auth");
    let e = t.owner(|| admin_call(crate::compute_admin::APPROVE, &ana, json!({"request": req, "confirmToken": ana_tok}))).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, compute::codes::OWNER_ONLY), "admin login: {e:?}");
    for (who, label) in [(agent(&ws), "agent"), (Who::Wrong, "app pass")] {
        let e = t.owner(|| admin_call(crate::compute_admin::APPROVE, &who, json!({"request": req, "confirmToken": tok()}))).unwrap_err();
        assert!(e.0 == 401 || e.0 == 403, "{label}: {e:?}");
    }
    let e = t.owner(|| admin_call(crate::compute_admin::APPROVE, &Who::Owner, json!({"request": req}))).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, admin::codes::VAULT_CONFIRM_REQUIRED));
    let other = admin_seams::vault_handle().confirm.mint(admin::CONFIRM_ACTION, Some("car_other"), "owner", "local-auth");
    let e = t.owner(|| admin_call(crate::compute_admin::APPROVE, &Who::Owner, json!({"request": req, "confirmToken": other}))).unwrap_err();
    assert_eq!((e.0, e.1.as_str()), (403, admin::codes::VAULT_CONFIRM_REQUIRED));
    let o = t.owner(|| offer_row(&oid));
    assert!(o.statement.is_none() && o.state == "waiting_approval", "nothing signed");
}

/// S1: an accepted offer can still be withdrawn before it lands: the
/// partner hears of it and the node is never told.
#[test]
fn an_accepted_offer_can_be_withdrawn_before_it_lands() {
    let _c = compute_on();
    let t = two();
    let (node, _) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    t.owner(|| call(SHARE_WITHDRAW, &Who::Owner, json!({"offer": oid}), None)).unwrap();
    assert_eq!(t.owner(|| offer_row(&oid)).state, "withdrawn");
    assert_eq!(t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &oid).unwrap()).state, "withdrawn");
    admin_cmds(&node.id);
    t.owner(|| try_assign(&oid)).unwrap();
    t.owner(tick);
    assert!(admin_cmds(&node.id).is_empty(), "the node is never told");
}

/// S7: "Decide later" gives no workspace any use of the node.
#[test]
fn decide_later_gives_no_workspace_the_node() {
    let _c = compute_on();
    let t = two();
    let (_, node_key) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| {
        workspace("a", false, false);
        workspace("b", false, true);
    });
    t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    t.owner(|| try_assign(&oid)).unwrap();
    // Placement only ever looks at nodes a workspace holds a grant on
    // (compute_place: "only nodes this workspace holds a grant on"), so no
    // grant means no workspace's job lands there.
    let nid = format!("n-{}", crypto::random_id().unwrap());
    t.partner(|| {
        let h = k2_core::db::shared();
        let binding = sa::inbox(&h.lock(), &oid).unwrap().code_binding.unwrap();
        let (r, e) = share_enrol(&binding, &node_key.fingerprint()).unwrap();
        store::insert_pending_node(&h.lock(), &nid, &e.name, &node_key.fingerprint(), &node_key.spki_pem(), &BTreeMap::new(), "share", "000000", 5).unwrap();
        share_enrolled(&nid, &r);
        let grants: i64 = h.lock().query_row("SELECT COUNT(*) FROM compute_node_grants WHERE node_id = ?1", rusqlite::params![nid], |r| r.get(0)).unwrap();
        assert_eq!(grants, 0, "decide later: no grant, so no workspace's job goes there");
    });
}


/// A person's confirm for turning sharing switches on (`keys` as bound).
fn switch_token(keys: &str) -> String {
    admin_seams::vault_handle().confirm.mint(k2_core::compute::trust::CONFIRM_TRUST, Some(&format!("{SWITCH_BOUND_PREFIX}{keys}")), "owner", "local-auth")
}

fn setting(key: &str) -> Option<String> {
    admin::setting(&k2_core::db::shared().lock(), key)
}

/// R2-M1: turning offers in (or sharing by offer) ON is the owner's, in
/// person: no confirm, a confirm for another switch, an Admin login with a
/// valid confirm of its own, an agent: all refused, nothing changed. OFF is
/// a plain tap by the owner or an Admin.
#[test]
fn turning_offers_on_is_the_owners_in_person() {
    let _c = compute_on();
    let t = two();
    t.partner(|| {
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": false}), None).unwrap();
        let before = setting(sa::SETTING_OFFERS_IN);
        let e = call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": true}), None).unwrap_err();
        assert_eq!((e.0, e.1.as_str()), (403, "vault_confirm_required"), "no confirm");
        let e = call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": true, "confirmToken": switch_token("byAssign")}), None).unwrap_err();
        assert_eq!(e.1, "vault_confirm_required", "a confirm for another switch");
        let ana = Who::Login { username: "ana".into(), role: k2_core::connect_users::Role::Admin };
        let ana_tok = admin_seams::vault_handle().confirm.mint(k2_core::compute::trust::CONFIRM_TRUST, Some(&format!("{SWITCH_BOUND_PREFIX}offersIn")), "connect:ana", "local-auth");
        let e = call(SHARE_SETTINGS_SET, &ana, json!({"offersIn": true, "confirmToken": ana_tok}), None).unwrap_err();
        assert_eq!((e.0, e.1.as_str()), (403, compute::codes::OWNER_ONLY), "an Admin login, even with its own confirm");
        let ws = workspace("w", true, true);
        assert_eq!(call(SHARE_SETTINGS_SET, &agent(&ws), json!({"offersIn": true, "confirmToken": switch_token("offersIn")}), None).unwrap_err().0, 403);
        assert_eq!(setting(sa::SETTING_OFFERS_IN), before, "nothing changed");
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": true, "confirmToken": switch_token("offersIn")}), None).unwrap();
        assert!(sa::offers_in_on(&k2_core::db::shared().lock()));
        // A refused call changes nothing: an Admin turning offers off while
        // also asking for the owner's seat-requests switch is refused whole.
        let e = call(SHARE_SETTINGS_SET, &ana, json!({"offersIn": false, "seatRequestsIn": true}), None).unwrap_err();
        assert_eq!((e.0, e.1.as_str()), (403, compute::codes::OWNER_ONLY));
        assert!(sa::offers_in_on(&k2_core::db::shared().lock()), "offers stay on: nothing was written");
        // OFF: an Admin's plain tap.
        call(SHARE_SETTINGS_SET, &ana, json!({"offersIn": false}), None).unwrap();
        assert!(!sa::offers_in_on(&k2_core::db::shared().lock()));
        // Both on in one call: one confirm bound to both.
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"byAssign": true, "offersIn": true, "confirmToken": switch_token("byAssign,offersIn")}), None).unwrap();
        assert!(sa::offers_in_on(&k2_core::db::shared().lock()) && sa::by_assign_on(&k2_core::db::shared().lock()));
    });
}

/// The phone rule on the route (phone-agent-access): turning a sharing
/// switch on with a confirm the phone gave, or from a paired phone at all,
/// answers `desktop_only` and changes nothing; Touch ID at the Mac goes
/// through, and a phone turns it off with a plain tap.
#[test]
fn a_phone_never_turns_sharing_on() {
    let _c = compute_on();
    let t = two();
    t.partner(|| {
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": false, "byAssign": false}), None).unwrap();
        let phone_tok = |keys: &str| admin_seams::vault_handle().confirm.mint(k2_core::compute::trust::CONFIRM_TRUST, Some(&format!("{SWITCH_BOUND_PREFIX}{keys}")), "owner", crate::vault_routes::phone::METHOD);
        for (body, keys) in [(json!({"offersIn": true}), "offersIn"), (json!({"byAssign": true}), "byAssign")] {
            let mut b = body.clone();
            b["confirmToken"] = json!(phone_tok(keys));
            let e = call(SHARE_SETTINGS_SET, &Who::Owner, b, None).unwrap_err();
            assert_eq!((e.0, e.1.as_str()), (403, crate::agent_access::DESKTOP_ONLY), "{keys}: a confirm the phone gave: {}", e.2);
        }
        let own = Who::Login { username: "own".into(), role: k2_core::connect_users::Role::Owner };
        let ph = crate::agent_access::Phone { username: "own".into(), session_id: "s".into(), device_id: "d".into() };
        let e = crate::agent_access::presence::with_answer_phone(Some(ph.clone()), || call(SHARE_SETTINGS_SET, &own, json!({"offersIn": true}), None)).unwrap_err();
        assert_eq!((e.0, e.1.as_str()), (403, crate::agent_access::DESKTOP_ONLY), "a paired phone, before any confirm: {}", e.2);
        let db = k2_core::db::shared();
        assert!(!sa::offers_in_on(&db.lock()) && !sa::by_assign_on(&db.lock()), "nothing changed");
        call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": true, "confirmToken": switch_token("offersIn")}), None).unwrap();
        assert!(sa::offers_in_on(&db.lock()), "Touch ID at the Mac");
        crate::agent_access::presence::with_answer_phone(Some(ph), || call(SHARE_SETTINGS_SET, &own, json!({"offersIn": false}), None)).unwrap();
        assert!(!sa::offers_in_on(&db.lock()), "a phone turns it off with a tap");
    });
}

/// R2-M2: turning offers in OFF closes what's stored: a waiting offer is
/// no longer listed and can't be accepted; an accepted one gets no code and
/// can't enrol. A machine already joined stays.
#[test]
fn offers_off_closes_stored_offers() {
    let _c = compute_on();
    let t = two();
    let (_, k1) = t.owner(|| owned_node("a1", "policy", FEATURES));
    t.owner(|| owned_node("a2", "policy", FEATURES));
    let waiting = t.owner(|| file_and_approve("a1", &Who::Owner, json!({})));
    let accepted = t.owner(|| file_and_approve("a2", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&accepted, Some("none"))).unwrap();
    t.owner(|| try_assign(&accepted)).unwrap();
    let binding = t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &accepted).unwrap().code_binding.unwrap());
    let node2_fp = t.owner(|| store::live_node_by_name(&k2_core::db::shared().lock(), "a2").unwrap().fingerprint);
    t.partner(|| call(SHARE_SETTINGS_SET, &Who::Owner, json!({"offersIn": false}), None)).unwrap();
    let list = t.partner(|| call(SHARED, &Who::Owner, json!({}), None)).unwrap();
    assert!(list["offers"].as_array().unwrap().is_empty(), "not listed: {list}");
    let e = t.partner(|| owner_accept(&waiting, Some("none"))).unwrap_err();
    assert_eq!(e.1, scodes::OFFERS_OFF);
    assert_eq!(t.partner(|| sa::inbox(&k2_core::db::shared().lock(), &waiting).unwrap()).state, "offered", "nothing accepted");
    test_seams::reset_rate();
    let e = t.partner(|| receive(&t.owner_peer.fingerprint, OWNER, KIND_CODE, &json!({"offerId": accepted}))).unwrap_err();
    assert_eq!(e.code, scodes::NO_OPEN_OFFER, "no code for an accepted offer while off");
    assert!(t.partner(|| share_enrol(&binding, &node2_fp)).is_none(), "no enrol while off");
    let _ = k1;
}

/// R2-S2: a withdraw stays withdrawn: a later try's outcome (the next try,
/// or a failure) never moves it back, and makes no "failed" note.
#[test]
fn a_withdraw_is_never_undone() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    let o = t.owner(|| offer_row(&oid));
    t.owner(|| call(SHARE_WITHDRAW, &Who::Owner, json!({"offer": oid}), None)).unwrap();
    t.owner(|| next_try(&o, "the node is offline"));
    assert_eq!(t.owner(|| offer_row(&oid)).state, "withdrawn");
    let notes = t.owner(|| notes_with("failed:"));
    t.owner(|| fail(&o, "z13flow", "gave up"));
    assert_eq!(t.owner(|| offer_row(&oid)).state, "withdrawn");
    assert_eq!(t.owner(|| notes_with("failed:")), notes, "no failed note for a withdrawn offer");
    let moved = t.owner(|| sa::set_offer_try(&k2_core::db::shared().lock(), &oid, "connecting", None, None, compute::now())).unwrap();
    assert!(!moved);
}

/// S5: an offer signed but never sent (the peer unreachable) expires.
#[test]
fn a_signed_offer_expires() {
    let _c = compute_on();
    let t = two();
    t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.owner(|| {
        k2_core::db::shared()
            .lock()
            .execute("UPDATE compute_share_offers SET state = 'signed', expires_at = ?2 WHERE id = ?1", rusqlite::params![oid, compute::now() - 1])
            .unwrap();
        tick();
    });
    assert_eq!(t.owner(|| offer_row(&oid)).state, "expired");
}

/// F-2: only the peer's own "no such route" makes it too old. A relay's
/// 404 while the server is down, or a 5xx, is "unreachable": the offer
/// waits and is sent again; the peer's own refusals are final.
#[test]
fn an_unreachable_peer_is_not_too_old() {
    assert_eq!(peer_answer(404, "", r#"{"error":"route not found"}"#), PeerAnswer::TooOld);
    assert_eq!(peer_answer(404, "not_found", r#"{"error":{"code":"not_found"}}"#), PeerAnswer::TooOld);
    assert_eq!(peer_answer(404, "", "<html>no tunnel for this host</html>"), PeerAnswer::Unreachable, "a relay's 404 while the server is down");
    assert_eq!(peer_answer(404, "", ""), PeerAnswer::Unreachable);
    assert_eq!(peer_answer(502, "", "bad gateway"), PeerAnswer::Unreachable);
    assert_eq!(peer_answer(503, "booting", ""), PeerAnswer::Unreachable);
    assert_eq!(peer_answer(404, scodes::NO_OPEN_OFFER, ""), PeerAnswer::Refused);
    assert_eq!(peer_answer(409, scodes::OFFERS_OFF, ""), PeerAnswer::Refused);
    assert_eq!(peer_answer(429, scodes::TOO_MANY_OFFERS, ""), PeerAnswer::Refused);
}

/// A job of workspace `ws` on node `node`, in `state` (the Plan shape as
/// compute_displace_tests builds it).
fn a_job(conn: &rusqlite::Connection, id: &str, node: &str, ws: &str, state: &str) {
    use k2_core::compute::proto::frames::{JobLimits, Plan};
    let plan = Plan {
        class: None,
        session_id: None,
        est_secs: None,
        est_p90_secs: None,
        ws_max_running: None,
        job_id: id.into(),
        node_id: node.into(),
        workspace_id: ws.into(),
        workspace_label: ws.into(),
        requested_by: format!("agent:{ws}"),
        argv: vec!["true".into()],
        env: BTreeMap::new(),
        cwd: None,
        limits: JobLimits { max_secs: 3600, cpu_millis: Some(1000), mem_bytes: Some(1 << 30), disk_bytes: 1, log_cap_bytes: 1 },
        src: None,
        exclusive: false,
        created_at: 1,
        needs: Vec::new(),
        artifacts: Vec::new(),
        stall_secs: None,
        secret_env: Vec::new(),
        tier: None,
        cache: None,
        src_path: None,
        submitter: None,
        submitter_max_running: None,
        packages: Vec::new(),
        git_access: Vec::new(),
        receipt_v: None,
        gpu: None,
        gpu_mem: None,
        cache_commit: None,
        cache_ref: None,
        setup: Vec::new(),
        cpus_burst: None,
        provenance: None,
        network: None,
        userns: false,
        no_addr_filter: false,
        with: Vec::new(),
    };
    store::insert_job(conn, &store::NewJob { plan: &plan, client_job_id: id, session_id: None, request_sha256: "h", detach: false, retry_interrupted: false, ctl: Default::default() })
        .expect("insert job");
    conn.execute("UPDATE compute_jobs SET state = ?2 WHERE id = ?1", rusqlite::params![id, state]).expect("state");
}

/// The partner's node for offer `oid`, joined and active (its id).
fn joined(t: &Two, oid: &str, node_key: &SigningKey) -> String {
    t.partner(|| owner_accept(oid, Some("none"))).unwrap();
    t.owner(|| try_assign(oid)).unwrap();
    let nid = format!("n-{}", crypto::random_id().unwrap());
    t.partner(|| {
        let h = k2_core::db::shared();
        let binding = sa::inbox(&h.lock(), oid).unwrap().code_binding.unwrap();
        let (r, e) = share_enrol(&binding, &node_key.fingerprint()).unwrap();
        store::insert_pending_node(&h.lock(), &nid, &e.name, &node_key.fingerprint(), &node_key.spki_pem(), &BTreeMap::new(), "share", "000000", 5).unwrap();
        share_enrolled(&nid, &r);
        assert_eq!(store::node_by_id(&h.lock(), &nid).unwrap().state, "active");
    });
    nid
}

/// F-1: the owner revokes with nothing running on the partner's side: the
/// partner's node row goes at once, so the same machine shared again can
/// enroll again.
#[test]
fn a_revoke_retires_the_partners_node_row() {
    let _c = compute_on();
    let t = two();
    let (node, node_key) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    let nid = joined(&t, &oid, &node_key);
    t.owner(|| notify_change(&node, PARTNER, "revoked", None));
    t.partner(|| {
        let h = k2_core::db::shared();
        assert_eq!(sa::inbox(&h.lock(), &oid).unwrap().state, "ended");
        assert_eq!(store::node_by_id(&h.lock(), &nid).unwrap().state, "revoked", "the partner's node row goes with the share");
        assert!(store::live_node_by_fp(&h.lock(), &node_key.fingerprint()).is_none(), "so the same machine can enroll again");
    });
}

/// F-1 (the Steward's condition): with a job running there, the revoke
/// takes the node out of scheduling at once (paused as draining, before
/// anything else), cancels the queued job, and leaves the running one to
/// finish, as the owner's revoke says; the row goes when it ends.
#[test]
fn a_revoke_stops_new_jobs_and_lets_the_running_one_finish() {
    let _c = compute_on();
    // The retiring set is a file under the K2 home: a temp one here.
    let home = k2_core::test_env::short_tmp(format!("k2f1{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
    std::fs::create_dir_all(&home).unwrap();
    let _k5 = k2_core::test_env::EnvVar::remove("K5_HOME_OVERRIDE");
    let _k2 = k2_core::test_env::EnvVar::set("K2_HOME_OVERRIDE", &home);
    let t = two();
    let (node, node_key) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    let nid = joined(&t, &oid, &node_key);
    let ws = t.partner(|| workspace("w", false, false));
    t.partner(|| {
        let h = k2_core::db::shared();
        a_job(&h.lock(), "j-run", &nid, &ws, "running");
        a_job(&h.lock(), "j-queued", &nid, &ws, "queued");
    });
    t.owner(|| notify_change(&node, PARTNER, "revoked", None));
    t.partner(|| {
        let h = k2_core::db::shared();
        let n = store::node_by_id(&h.lock(), &nid).unwrap();
        assert_eq!(n.controller_pause.as_deref(), Some("draining"), "out of scheduling at once: no new job goes there");
        assert_eq!(store::job_by_id(&h.lock(), "j-queued").unwrap().state, k2_core::compute::proto::frames::JobState::Cancelled.as_str(), "the queued job is cancelled");
        assert_eq!(store::job_by_id(&h.lock(), "j-run").unwrap().state, k2_core::compute::proto::frames::JobState::Running.as_str(), "the running job finishes");
        assert!(compute::access::retiring_at(&compute::access::retiring_path()).contains_key(&nid), "the row goes once it ends");
    });
}

/// F-4: the node answers a genuine `replayed` (the offer's id was used
/// there and its line is gone): the offer ends failed; with its line on
/// the node (an earlier attempt landed) it becomes active instead.
#[test]
fn a_replayed_assign_without_its_line_ends_the_offer() {
    let _c = compute_on();
    let t = two();
    let (node, _) = t.owner(|| owned_node("z13flow", "policy", FEATURES));
    let replayed = |oid: &str| {
        let cmds = admin_cmds(&node.id);
        let ctl = SigningKey::from_pkcs8_pem(&admin_seams::key_pem()).unwrap();
        let cmd = wire::open(cmds.last().expect("an assign").to_json().unwrap().as_bytes(), ctl.spki_der()).unwrap().cmd;
        let r = wire::AdminResult::refused(&cmd.cmd_id, "", &wire::AdminRefusal::new(wire::code::REPLAYED, "this offer was already used"));
        assert!(t.owner(|| on_admin_result(&node.id, &r)));
        assert_eq!(t.owner(|| offer_row(oid)).state, "connecting", "{oid}: the servers list decides");
    };
    let line = |oid: &str, state: &str| k2_core::compute::share::ServerRow {
        slot: 1,
        label: PARTNER.into(),
        fp: Some(t.partner_fp.clone()),
        state: state.into(),
        trust: "team".into(),
        limits: pshare::ShareLimits::new_server(pshare::Trust::Team, false),
        usage: None,
        expires_at: None,
        added_at: Some(1),
        added_by: Some(format!("owner-assign:{oid}")),
    };
    // No line of it on the node (an old revoked one only): failed.
    let oid = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&oid, Some("none"))).unwrap();
    admin_cmds(&node.id);
    t.owner(|| try_assign(&oid)).unwrap();
    replayed(&oid);
    t.owner(|| on_mirror(&node, &[line("old", "revoked")]));
    let o = t.owner(|| offer_row(&oid));
    assert_eq!(o.state, "failed", "a genuine replay ends the offer: {:?}", o.last_error);
    // Its line already active there (an earlier attempt landed): active.
    let oid2 = t.owner(|| file_and_approve("z13flow", &Who::Owner, json!({})));
    t.partner(|| owner_accept(&oid2, Some("none"))).unwrap();
    admin_cmds(&node.id);
    t.owner(|| try_assign(&oid2)).unwrap();
    replayed(&oid2);
    t.owner(|| on_mirror(&node, &[line(&oid2, "active")]));
    assert_eq!(t.owner(|| offer_row(&oid2)).state, "active");
}

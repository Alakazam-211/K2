//! `compute.node.remove` (0.46.20) on the real routes: an agent asks
//! through `/cli/permission/request`, a person answers through
//! `POST /cli/thread/answer`, and Allow runs the node remove route's own
//! removal as the owner. Compute is turned on for this thread only.

use std::collections::BTreeMap;

use k2_core::compute::proto::crypto;
use k2_core::compute::proto::frames::JobState;
use k2_core::connect_users::Role;
use k2_core::permission::request::RequestState;
use serde_json::{json, Value};

use super::super::compute::test_seams::COMPUTE_ON;
use super::super::held::tests::{agent, answer_as, ask, ask_ok, ask_refused, below_floor, card_of, id_of, last_turn, login, row, seed, view, Ws};

const ACTION: &str = "compute.node.remove";

/// Compute on (or off) for this thread; restored on drop.
struct ComputeOn;
impl ComputeOn {
    fn set(on: bool) -> ComputeOn {
        COMPUTE_ON.with(|c| c.set(Some(on)));
        ComputeOn
    }
}
impl Drop for ComputeOn {
    fn drop(&mut self) {
        COMPUTE_ON.with(|c| c.set(None));
    }
}

/// An active node named `<tag>-…`: `(id, name)`.
fn node(tag: &str) -> (String, String) {
    let name = format!("{tag}-{}", &crypto::random_id().expect("id")[..6]);
    (enroll(&name), name)
}

/// Enroll and confirm a node under `name` (a new id each time).
fn enroll(name: &str) -> String {
    let id = format!("node-rm-{}", crypto::random_id().expect("id"));
    let db = k2_core::db::shared();
    let conn = db.lock();
    let labels = BTreeMap::from([("os".to_string(), "linux".to_string())]);
    k2_core::compute::store::insert_pending_node(&conn, &id, name, &crypto::sha256_hex(id.as_bytes()), "pem", &labels, "owner", "123456", 5).expect("enroll");
    k2_core::compute::store::confirm_node(&conn, &id, "owner", 6).expect("confirm");
    id
}

fn state(node_id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::compute::store::node_by_id(&conn, node_id).expect("the node row").state
}

/// A job on `node_id` in `st`.
fn job(node_id: &str, st: JobState) -> String {
    let id = format!("job-rm-{}", crypto::random_id().expect("id"));
    let db = k2_core::db::shared();
    let conn = db.lock();
    crate::compute_ws::tests::job_on(&conn, &id, node_id);
    if st != JobState::Queued {
        k2_core::compute::store::set_job_state(&conn, &id, st, None, None, k2_core::compute::now()).expect("job state");
    }
    id
}

fn job_state(id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::compute::store::job_by_id(&conn, id).expect("the job").state
}

/// The node's `remove_card` compute events: `(actor, detail)`.
fn card_events(node_id: &str) -> Vec<(String, Value)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = conn.prepare("SELECT actor, detail_json FROM compute_events WHERE kind = 'remove_card' AND node_id = ?1 ORDER BY id").expect("prepare");
    let rows: Vec<(String, String)> =
        st.query_map([node_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).expect("query").map(|x| x.expect("row")).collect();
    rows.into_iter().map(|(a, d)| (a, serde_json::from_str(&d).expect("detail json"))).collect()
}

/// The card's Access Audit lines for one node.
fn audit(name: &str) -> Vec<Value> {
    let needle = format!("node={name} ");
    k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|e| e["event"] == crate::compute_node_remove::REMOVE_AUDIT && e["outcome"].as_str().unwrap_or("").contains(&needle))
        .collect()
}

fn values_of(vw: &Value) -> Vec<(String, String)> {
    vw["values"]
        .as_array()
        .unwrap_or_else(|| panic!("no values: {vw}"))
        .iter()
        .map(|kv| (kv["key"].as_str().expect("key").to_string(), kv["value"].as_str().expect("value").to_string()))
        .collect()
}

fn doc(ws: &Ws, card: &str) -> k2_core::overlay::doc::OverlayDoc {
    k2_core::overlay::get_thread_doc(&ws.conv, card).expect("doc read").expect("card doc")
}

/// An Owner-floor, one-click, admin-tier card whose words name the node and
/// what approving does, with the node's facts and what it is doing now; the
/// ask pins the node, which the agent can never send itself; compute off,
/// nothing asks.
#[test]
fn the_card_is_the_owners_admin_tier_and_names_the_node_and_its_state() {
    let _db = k2_core::db::scoped_for_test();
    use k2_core::permission::catalog::{Direction, Floor, Grant, Proof};
    let r = super::super::find(ACTION).expect("compute.node.remove registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant, r.spec.direction), (Floor::Owner, Proof::Click, Grant::OneTime, Direction::Tighten));
    assert!(crate::routes::route_policy::lookup(super::REMOVE_ROUTE).and_then(|x| x.post).is_some(), "the route the card stands in for");
    assert!(super::super::not_cardable().iter().all(|n| n.id != ACTION), "a card, not a not-cardable row");

    let _home = crate::test_support::TempHome::new();
    let _on = ComputeOn::set(true);
    let ws = seed("rmw");
    let (node_id, name) = node("rm-a");
    job(&node_id, JobState::Running);
    job(&node_id, JobState::Queued);
    job(&node_id, JobState::Queued);

    // The agent may not pin a node itself; a node that isn't there is no card.
    let (s, v) = ask(&ws, ACTION, json!({ "node": name, "nodeId": "node-forged" }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    assert!(v["error"]["hint"].as_str().unwrap_or("").contains("unknown value nodeId="), "{v}");
    let hint = ask_refused(&ws, ACTION, json!({ "node": "no-such-node" }));
    assert_eq!(hint, format!("no compute node 'no-such-node' on this server ({} compute nodes)", k2_core::brand::CLI_NAME));

    let v = ask_ok(&ws, ACTION, json!({ "node": name }));
    assert_eq!(row(&id_of(&v)).params, json!({ "node": name, "nodeId": node_id }), "the asked node is pinned beside its name");
    let card = card_of(&v);
    let vw = view(&ws, &card);
    assert_eq!(vw["setting"], "This server's compute machines", "{vw}");
    assert_eq!(vw["whatChanges"], format!("Remove {name} from this server's compute list."), "{vw}");
    assert_eq!(
        vw["consequences"],
        format!(
            "Approving removes {name} from this server's compute list: no more jobs are placed on it, for any workspace. Jobs waiting for it or running on it now are stopped and marked cancelled. The machine itself is not wiped. To use it again, the owner adds it back ({} compute node add) and confirms it on that machine.",
            k2_core::brand::CLI_NAME
        ),
        "{vw}"
    );
    assert_eq!(vw["scope"], format!("{name}, for every workspace on this server"), "{vw}");
    assert_eq!(vw["duration"], "until the owner adds it back", "{vw}");
    assert_eq!(vw["approvers"]["floor"], "owner", "{vw}");
    assert_eq!(crate::card_view::tier_kind(&doc(&ws, &card)), Some(("admin", "permission".to_string())), "an admin-tier card, never general");
    let values = values_of(&vw);
    assert_eq!(
        values,
        vec![
            ("workspace".to_string(), ws.handle.clone()),
            ("node".to_string(), name.clone()),
            (name.clone(), "linux · size not reported yet · owned by this server".to_string()),
            ("now".to_string(), "taking jobs · 1 job running · 2 jobs waiting".to_string()),
        ],
        "{vw}"
    );
    // What it is doing now is read whenever the card is drawn (outside the
    // text hash, so the card never goes stale for it).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::compute::store::set_controller_pause(&conn, &node_id, Some("draining"), "owner", 9).expect("drain");
    }
    let req = row(&id_of(&v));
    let drawn = crate::permission::present::item_view(&req, r.spec);
    assert_eq!(
        drawn.values.last().map(|kv| (kv.key.as_str(), kv.value.as_str())),
        Some(("now", "draining (finishing its jobs, taking no new ones) · 1 job running · 2 jobs waiting"))
    );
    assert_eq!(crate::permission::present::text_hash_of(r.spec, &crate::permission::present::ctx_of(&req)), req.text_hash, "the words still hold");

    // An Admin is below the card's floor (the route is the owner's alone).
    let admin = login("rmadm", Role::Admin);
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow" })), "owner");
    assert_eq!(state(&node_id), "active", "nothing removed");

    // Compute off: nothing asks.
    let _off = ComputeOn::set(false);
    assert!(ask_refused(&ws, ACTION, json!({ "node": name })).contains("compute nodes are off"));
}

/// The agent can't remove it itself (a compute manager neither); Deny
/// changes nothing; the owner's Allow removes it as the owner with the
/// route's own removal: its jobs cancelled, recorded with who asked.
#[test]
fn allow_removes_the_node_as_the_owner_and_deny_changes_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _on = ComputeOn::set(true);
    let ws = seed("rmd");
    let ws2 = seed("rma");
    let (node_id, name) = node("rm-b");
    let running = job(&node_id, JobState::Running);
    let queued = job(&node_id, JobState::Queued);

    // The agent itself: refused, a compute manager too; nothing changes.
    for manage in [false, true] {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET agents_can_manage_compute = ?1 WHERE id = ?2", rusqlite::params![manage as i64, ws.id]).expect("manage");
        drop(conn);
        let e = crate::compute_node_remove::node_remove(&agent(&ws), json!({ "node": name }).to_string().as_bytes()).expect_err("an agent never removes a node");
        assert_eq!((e.status, e.code), (403, "owner_only"), "manage={manage}");
    }
    assert_eq!(state(&node_id), "active");

    // Deny: nothing changes, nothing is recorded.
    let v = ask_ok(&ws, ACTION, json!({ "node": name }));
    let (s, a) = answer_as("owner", &ws, &card_of(&v), json!({ "answer": "Deny", "reason": "not this one" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Denied);
    assert_eq!(state(&node_id), "active", "deny changes nothing");
    assert_eq!((job_state(&running).as_str(), job_state(&queued).as_str()), ("running", "queued"), "deny cancels no job");
    assert!(card_events(&node_id).is_empty() && audit(&name).is_empty(), "deny records nothing");

    // Allow (the owner), asked by another agent: removed, as the owner.
    let v = ask_ok(&ws2, ACTION, json!({ "node": name }));
    let (s, a) = answer_as("owner", &ws2, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Approved);
    assert_eq!(state(&node_id), "revoked", "allow removed it");
    assert_eq!((job_state(&running).as_str(), job_state(&queued).as_str()), ("cancelled", "cancelled"), "the route's own removal");
    let asked_by = format!("agent:{}", ws2.handle);
    assert_eq!(
        card_events(&node_id),
        vec![("owner".to_string(), json!({ "name": name, "jobsCancelled": 2, "askedBy": asked_by, "via": "permission-card" }))]
    );
    let lines = audit(&name);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["user"], "owner", "{lines:?}");
    assert_eq!(lines[0]["outcome"], format!("node={name} jobsCancelled=2 askedBy={asked_by} via=permission-card"), "{lines:?}");
    let turn = last_turn(&ws2);
    assert!(turn.contains(&format!("{name} is off this server's compute list now: no more jobs are placed on it; 2 jobs waiting or running there were cancelled.")), "{turn}");
}

/// A card whose node went before the click (removed already, or removed
/// and added again under the same name) is stale, says which, and removes
/// nothing.
#[test]
fn a_stale_card_says_why_and_removes_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _on = ComputeOn::set(true);

    // Removed already (the owner, in a terminal).
    let ws = seed("rms");
    let (node_id, name) = node("rm-c");
    let v = ask_ok(&ws, ACTION, json!({ "node": name }));
    crate::compute_node_remove::node_remove(&crate::compute_routes::Who::Owner, json!({ "node": name }).to_string().as_bytes()).expect("the owner removes it");
    let (s, a) = answer_as("owner", &ws, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&v));
    assert_eq!(r.state, RequestState::Stale, "{a}");
    assert_eq!(r.result_message.as_deref(), Some(format!("{name} is not on this server's compute list any more: it was removed already").as_str()));
    assert!(card_events(&node_id).is_empty() && audit(&name).is_empty(), "a stale card records no removal");

    // Removed and added again since: the new machine stays.
    let ws2 = seed("rmr");
    let (old_id, name) = node("rm-d");
    let v = ask_ok(&ws2, ACTION, json!({ "node": name }));
    crate::compute_node_remove::node_remove(&crate::compute_routes::Who::Owner, json!({ "node": name }).to_string().as_bytes()).expect("removed");
    let new_id = enroll(&name);
    assert_ne!(new_id, old_id);
    let (s, a) = answer_as("owner", &ws2, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&v));
    assert_eq!(r.state, RequestState::Stale, "{a}");
    assert_eq!(
        r.result_message.as_deref(),
        Some(
            format!("{name} was removed and added to this server again after this was asked, and this card was for the machine that was removed. Ask again if the new {name} should go too")
                .as_str()
        )
    );
    let turn = last_turn(&ws2);
    assert!(turn.contains(&format!("stale: {name} was removed and added to this server again")) && turn.ends_with("Nothing was applied."), "{turn}");
    assert_eq!(state(&new_id), "active", "the new machine is not removed");
    assert!(card_events(&new_id).is_empty() && audit(&name).is_empty());
}

/// A node renamed between the ask and the Allow: the card still holds (the
/// pinned id is the same machine), and the result line, the compute event
/// and the audit line name it as it is now.
#[test]
fn a_node_renamed_after_the_ask_is_removed_and_named_as_it_is_now() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _on = ComputeOn::set(true);
    let ws = seed("rmn");
    let (node_id, old) = node("rm-e");
    let v = ask_ok(&ws, ACTION, json!({ "node": old }));
    let new = format!("{old}-renamed");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::compute::store::rename_node(&conn, &node_id, &new).expect("rename");
    }
    let (s, a) = answer_as("owner", &ws, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert_eq!(state(&node_id), "revoked", "the pinned machine went");
    let turn = last_turn(&ws);
    assert!(turn.contains(&format!("{new} is off this server's compute list now")), "{turn}");
    assert!(!turn.contains(&format!("{old} is off")), "{turn}");
    assert_eq!(card_events(&node_id)[0].1["name"], json!(new));
    assert_eq!(audit(&new).len(), 1);
}

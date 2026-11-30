//! B-4: the `/cli/compliance/*` routes. The §10.3 role tests (T-ROLE-*),
//! the Owner-only setting (the owner token with this computer's own user
//! check), the generic settings write and reset, the on-demand run that
//! saves nothing, the agent denylist and the purge's in-person confirm.

use std::sync::atomic::{AtomicI64, Ordering};

use k2_core::compliance::{
    CheckDef, CheckResult, CollectCtx, CollectError, Collected, EvalCtx, OwnerLabel, SourceKind, Subject,
};
use serde_json::{json, Value};

use super::*;
use crate::vault_routes::presence::{self, fake as seam};

/// This computer's owner check for the test thread (the presence module's
/// seam: no real prompt), cleared on drop.
struct Presence;

impl Presence {
    /// The person at this computer approves its prompt.
    fn approving() -> Self {
        seam::set(Some(seam::Fake { method: Some(presence::LOCAL_AUTH), approve: true }));
        Presence
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        seam::set(None);
    }
}

const WS_SALES: &str = "ws-0000-sales";
const WS_OPS: &str = "ws-0000-ops";
const WS_LOOSE: &str = "ws-0000-loose";
const SALES: &str = "sales-agent";
const OPS: &str = "ops-agent";
const LOOSE: &str = "loose-agent";
/// Weak-spot words only the Owner and Admins may read.
const WEAK: &[&str] = &["owner token", "NOPASSWD", "sudo", "nft"];

const AGENTS_CHECK: &str = "agents.test_isolation";
const SERVER_CHECK: &str = "encryption.test_firewall";

static AGENT_CHECKS: &[CheckDef] = &[CheckDef {
    id: AGENTS_CHECK,
    area: Area::Agents,
    group: Some("setup"),
    title: "Agents run isolated",
    criteria: &["CC6.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Turn on isolation for each agent.",
}];

static SERVER_CHECKS: &[CheckDef] = &[CheckDef {
    id: SERVER_CHECK,
    area: Area::Encryption,
    group: None,
    title: "The firewall drops what it doesn't allow",
    criteria: &["CC6.6"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Set the input policy to drop.",
}];

/// A collector that reports fixed lines.
struct Fixture {
    id: &'static str,
    area: Area,
    checks: &'static [CheckDef],
    facts: Value,
}

impl Collector for Fixture {
    fn id(&self) -> &'static str {
        self.id
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        self.area
    }
    fn checks(&self) -> &'static [CheckDef] {
        self.checks
    }
    fn collect(&self, _ctx: &CollectCtx) -> Result<Collected, CollectError> {
        Ok(Collected {
            raw: self.facts.to_string().into_bytes(),
            media_type: "application/json",
            query: format!("SELECT subject FROM {}", self.id.replace('.', "_")),
            source_kind: SourceKind::Constant,
            source_ref: "test".into(),
            facts: self.facts.clone(),
            redactions: Vec::new(),
            window: None,
        })
    }
    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let mut out = Vec::new();
        for l in facts["lines"].as_array().expect("fixture lines") {
            let check = self.checks.iter().find(|c| Some(c.id) == l["check"].as_str()).expect("a fixture check").id;
            let status = l["status"].as_str().and_then(Status::from_wire).expect("a status");
            let reason = l["reason"].as_str().expect("a reason");
            let subject = match l["kind"].as_str() {
                Some("server") => Subject::server(),
                _ => Subject::new(
                    SubjectKind::Agent,
                    l["id"].as_str().expect("an id"),
                    l["name"].as_str().expect("a name"),
                    l["owner"].as_str().map(str::to_string),
                ),
            };
            out.push(CheckResult::item(check, subject, status, reason));
        }
        out
    }
}

fn collectors(member_id: &str, other_id: &str) -> Vec<Arc<dyn Collector>> {
    let agents = Fixture {
        id: "agents.fixture",
        area: Area::Agents,
        checks: AGENT_CHECKS,
        facts: json!({ "lines": [
            { "check": AGENTS_CHECK, "kind": "server", "status": "gap", "reason": "sudo: daemon ALL=(ALL) NOPASSWD: ALL" },
            { "check": AGENTS_CHECK, "kind": "agent", "id": WS_SALES, "name": SALES, "owner": member_id, "status": "gap", "reason": "sales-agent can read the owner token" },
            { "check": AGENTS_CHECK, "kind": "agent", "id": WS_OPS, "name": OPS, "owner": other_id, "status": "pass", "reason": "ops-agent runs fenced" },
            { "check": AGENTS_CHECK, "kind": "agent", "id": WS_LOOSE, "name": LOOSE, "owner": null, "status": "gap", "reason": "loose-agent can read the owner token" },
        ]}),
    };
    let server = Fixture {
        id: "encryption.fixture",
        area: Area::Encryption,
        checks: SERVER_CHECKS,
        facts: json!({ "lines": [
            { "check": SERVER_CHECK, "kind": "server", "status": "gap", "reason": "nft input policy is accept" },
        ]}),
    };
    vec![Arc::new(agents), Arc::new(server)]
}

fn add_login(name: &str, role: Role) -> String {
    k2_core::connect_users::add_user(name, "a password 12345").expect("add the login");
    k2_core::connect_users::set_role(name, role).expect("its role");
    k2_core::connect_users::user_uuid(name).expect("read").expect("an id")
}

struct Env {
    engine: Arc<Engine>,
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
    clock: Arc<AtomicI64>,
}

impl Env {
    /// Logins `member-one` (principal of the sales agent) and `member-two`
    /// (of the ops agent); compliance off; nothing run.
    fn new() -> Self {
        let home = crate::test_support::TempHome::new();
        let db = k2_core::db::scoped_for_test();
        let member_id = add_login("member-one", Role::Member);
        let other_id = add_login("member-two", Role::Member);
        let clock = Arc::new(AtomicI64::new(k2_core::compliance::now_ms()));
        let mut env = RunEnv::new(k2_core::paths::k2_home());
        let c = Arc::clone(&clock);
        env.now = Arc::new(move || c.load(Ordering::SeqCst));
        env.server_id = "0123456789abcdef".into();
        let engine = Arc::new(Engine::new(env, collectors(&member_id, &other_id)));
        Env { engine, _db: db, _home: home, clock }
    }

    /// Compliance on, one saved run.
    fn with_run() -> Self {
        let e = Env::new();
        set_enabled(true);
        e.engine.run_now(RunRequest::manual("test", RunScope::All)).expect("a saved run");
        e
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx { engine: &self.engine, scheduler: None, vault: Some(crate::vault::ensure_test_vault()) }
    }

    fn store(&self) -> Store {
        Store::open_existing(&self.engine.env().store_root).expect("open").expect("the store exists")
    }

    /// The evidence id a collector wrote last.
    fn evidence_of(&self, collector: &str) -> String {
        self.store().latest_ok_evidence(collector).expect("read").expect("its evidence").id
    }

    fn advance_ms(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }
}

fn set_enabled(on: bool) {
    k2_core::app_settings::update(json!({ "compliance": { "enabled": on } })).expect("set compliance");
}

fn owner_login() -> Viewer {
    Viewer::Login { username: "owner-one".into(), role: Role::Owner }
}
fn admin() -> Viewer {
    Viewer::Login { username: "admin-one".into(), role: Role::Admin }
}
fn member() -> Viewer {
    Viewer::Login { username: "member-one".into(), role: Role::Member }
}
fn member_two() -> Viewer {
    Viewer::Login { username: "member-two".into(), role: Role::Member }
}
fn agent(ws: &str) -> Viewer {
    Viewer::Agent { workspace_id: ws.into() }
}
fn shell(ws: &str) -> Viewer {
    Viewer::Shell { workspace_id: ws.into() }
}

fn status_of(r: &CliResponse) -> u16 {
    r.status.split(' ').next().and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("status line {}", r.status))
}

fn json_of(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

fn get(ctx: &Ctx, path: &str, viewer: Viewer, params: &[(&str, &str)]) -> CliResponse {
    let params: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    handle_with(ctx, path, viewer, false, b"", &params, "test")
}

fn post(ctx: &Ctx, path: &str, viewer: Viewer, body: Value) -> CliResponse {
    handle_with(ctx, path, viewer, true, body.to_string().as_bytes(), &HashMap::new(), "test")
}

/// Every check id on a card body.
fn check_ids(card: &Value) -> Vec<String> {
    card["areas"]
        .as_array()
        .expect("areas")
        .iter()
        .flat_map(|a| a["checks"].as_array().expect("checks").iter())
        .map(|c| c["id"].as_str().expect("id").to_string())
        .collect()
}

/// Every item subject id on a card body.
fn item_ids(card: &Value) -> Vec<String> {
    card["areas"]
        .as_array()
        .expect("areas")
        .iter()
        .flat_map(|a| a["checks"].as_array().expect("checks").iter())
        .flat_map(|c| c["items"].as_array().expect("items").iter())
        .map(|i| i["subjectId"].as_str().expect("subjectId").to_string())
        .collect()
}

fn assert_no_weak_spots(body: &str) {
    for w in WEAK {
        assert!(!body.contains(w), "weak-spot detail \"{w}\" leaked: {body}");
    }
    for other in [OPS, WS_OPS, LOOSE, WS_LOOSE] {
        assert!(!body.contains(other), "another agent ({other}) leaked: {body}");
    }
}

// ── T-ROLE: the card ────────────────────────────────────────────────────

/// T-ROLE-1, T-ROLE-2: the owner token, the Owner and an Admin see every
/// area and item with full reasons.
#[test]
fn t_role_1_2_owner_and_admin_see_everything() {
    let e = Env::with_run();
    let ctx = e.ctx();
    for (viewer, role) in [(Viewer::OwnerToken, "owner"), (owner_login(), "owner"), (admin(), "admin")] {
        let r = get(&ctx, ROUTE_CARD, viewer, &[]);
        assert_eq!(status_of(&r), 200, "{}", r.body);
        let v = json_of(&r);
        assert_eq!(v["viewer"]["role"], role);
        assert_eq!(v["viewer"]["scope"], "server");
        // Card order: Encryption comes before Agents.
        assert_eq!(check_ids(&v), vec![SERVER_CHECK.to_string(), AGENTS_CHECK.to_string()]);
        let mut items = item_ids(&v);
        items.sort();
        assert_eq!(items, vec![WS_LOOSE.to_string(), WS_OPS.to_string(), WS_SALES.to_string()]);
        assert!(r.body.contains("owner token"), "full reasons: {}", r.body);
        assert!(r.body.contains("NOPASSWD"), "the server line: {}", r.body);
        assert_eq!(v["summary"], json!({ "pass": 0, "gap": 2, "unknown": 0 }));
        assert_eq!(v["banner"], BANNER);
        assert_eq!(v["enabled"], true);
        assert_eq!(v["ownerSplit"], "self");
        assert_eq!(v["serverId"], "0123456789abcdef");
        assert_eq!(v["lastRun"]["persisted"], true);
        assert_eq!(v["lastRun"]["collectorsTotal"], 2);
        assert!(v["lastRun"]["failedCollectors"].as_array().expect("failedCollectors").is_empty());
    }
}

/// T-ROLE-3, T-ROLE-9: a Member sees only the items whose principal is
/// their login id; no server-level check; the summary counts only those;
/// an agent with no principal is never shown.
#[test]
fn t_role_3_9_member_sees_only_own_items() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let r = get(&ctx, ROUTE_CARD, member(), &[]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["viewer"], json!({ "role": "member", "scope": "own" }));
    assert_eq!(check_ids(&v), vec![AGENTS_CHECK.to_string()]);
    assert_eq!(item_ids(&v), vec![WS_SALES.to_string()]);
    assert_eq!(v["summary"], json!({ "pass": 0, "gap": 1, "unknown": 0 }));
    assert!(v["lastRun"].get("failedCollectors").is_none(), "no server detail for a Member: {}", v["lastRun"]);
    assert_no_weak_spots(&r.body);
    // The other Member sees only the ops agent; keyed by login id.
    let r = get(&ctx, ROUTE_CARD, member_two(), &[]);
    assert_eq!(item_ids(&json_of(&r)), vec![WS_OPS.to_string()]);
    // A Member with no login on record sees nothing.
    let r = get(&ctx, ROUTE_CARD, Viewer::Login { username: "nobody-here".into(), role: Role::Member }, &[]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert!(check_ids(&json_of(&r)).is_empty(), "{}", r.body);
}

/// T-ROLE-4: a Member's evidence read: facts and raw null with the note for
/// an id their own items cite; the unknown-id 404 for one they don't.
#[test]
fn t_role_4_member_evidence_is_facts_null_or_404() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let own = e.evidence_of("agents.fixture");
    let server = e.evidence_of("encryption.fixture");
    let r = get(&ctx, ROUTE_EVIDENCE, member(), &[("id", own.as_str()), ("raw", "1")]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["facts"], Value::Null);
    assert_eq!(v["raw"], Value::Null);
    assert_eq!(v["rawNote"], RAW_NOTE);
    assert_no_weak_spots(&r.body);
    let unknown = get(&ctx, ROUTE_EVIDENCE, member(), &[("id", "ev_does_not_exist")]);
    let hidden = get(&ctx, ROUTE_EVIDENCE, member(), &[("id", server.as_str())]);
    assert_eq!(status_of(&hidden), 404, "{}", hidden.body);
    assert_eq!((hidden.status, hidden.body.clone()), (unknown.status, unknown.body.clone()), "one body for hidden and unknown");
}

/// Steward note: a Member's and an agent's evidence body is an allow-list,
/// exactly `{id, collector, collectedAt, staleAfter, outcome, selfReported,
/// facts: null, raw: null, rawNote}`; the query, the source, the error, the
/// label, the redactions and the raw hash and size never reach them. The
/// Owner's and an Admin's body is unchanged.
#[test]
fn member_and_agent_evidence_bodies_are_the_allow_list() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let own = e.evidence_of("agents.fixture");
    let mut want: Vec<&str> = OWN_EVIDENCE_KEYS.to_vec();
    want.sort_unstable();
    assert_eq!(want, vec!["collectedAt", "collector", "facts", "id", "outcome", "raw", "rawNote", "selfReported", "staleAfter"]);
    for viewer in [member(), agent(WS_SALES), shell(WS_SALES)] {
        for raw in ["0", "1"] {
            let r = get(&ctx, ROUTE_EVIDENCE, viewer.clone(), &[("id", own.as_str()), ("raw", raw)]);
            assert_eq!(status_of(&r), 200, "{}", r.body);
            let v = json_of(&r);
            let mut keys: Vec<&str> = v.as_object().expect("an object").keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, want, "{}: {}", viewer.label(), r.body);
            assert_eq!(v["id"], json!(own));
            assert_eq!(v["collector"], "agents.fixture@1");
            assert_eq!((v["facts"].clone(), v["raw"].clone(), v["rawNote"].clone()), (Value::Null, Value::Null, json!(RAW_NOTE)));
            assert!(!r.body.contains("SELECT"), "no query: {}", r.body);
        }
    }
    // The Owner's and an Admin's body keeps every field.
    for viewer in [Viewer::OwnerToken, admin()] {
        let v = json_of(&get(&ctx, ROUTE_EVIDENCE, viewer, &[("id", own.as_str())]));
        for k in ["runId", "query", "source", "error", "label", "rawSha256", "rawSize", "rawMediaType", "redactions", "facts"] {
            assert!(v.as_object().expect("an object").contains_key(k), "{k}: {v}");
        }
        assert!(v["query"].as_str().expect("query").starts_with("SELECT"), "{v}");
    }
}

/// T-ROLE-5, T-ROLE-7, T-ROLE-23 (run part): a Member, an agent and a shell
/// tab can't run the checks; nothing new is written.
#[test]
fn t_role_5_7_run_is_refused_below_admin() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let before = e.store().runs(200).expect("runs").len();
    for viewer in [member(), agent(WS_SALES), shell(WS_SALES), Viewer::ApiKey, Viewer::PassportOffVerb] {
        let label = viewer.label();
        let r = post(&ctx, ROUTE_RUN, viewer, json!({}));
        assert_eq!(status_of(&r), 403, "{label}: {}", r.body);
    }
    assert_eq!(e.store().runs(200).expect("runs").len(), before, "nothing ran");
    for viewer in [member(), agent(WS_SALES)] {
        let r = get(&ctx, ROUTE_RUNS, viewer, &[]);
        assert_eq!(status_of(&r), 403, "{}", r.body);
    }
    let r = get(&ctx, ROUTE_RUNS, admin(), &[("limit", "5")]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert_eq!(json_of(&r)["runs"].as_array().expect("runs").len(), 1);
}

/// T-ROLE-6: an agent's passport sees only its own lines; no raw.
#[test]
fn t_role_6_agent_sees_own_lines_and_no_raw() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let r = get(&ctx, ROUTE_CARD, agent(WS_SALES), &[]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["viewer"], json!({ "role": "agent", "scope": "own" }));
    assert_eq!(item_ids(&v), vec![WS_SALES.to_string()]);
    assert_no_weak_spots(&r.body);
    let own = e.evidence_of("agents.fixture");
    let r = get(&ctx, ROUTE_EVIDENCE, agent(WS_SALES), &[("id", own.as_str()), ("raw", "1")]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!((v["raw"].clone(), v["facts"].clone()), (Value::Null, Value::Null));
    // An agent with no lines of its own sees an empty card.
    let r = get(&ctx, ROUTE_CARD, agent("ws-0000-elsewhere"), &[]);
    assert!(check_ids(&json_of(&r)).is_empty(), "{}", r.body);
}

/// T-ROLE-8, T-ROLE-16–T-ROLE-19: a Voice & Chat login, an App pass, an API
/// key, an API cell passport, a remote-session grant, a passport off its
/// verbs and an unknown credential are each refused on every read.
#[test]
fn t_role_8_16_19_other_callers_are_refused() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let callers = [
        Viewer::Login { username: "voice-one".into(), role: Role::VoiceChat },
        Viewer::AppPass,
        Viewer::ApiKey,
        Viewer::ApiPassport,
        Viewer::RemoteGrant,
        Viewer::PassportOffVerb,
        Viewer::Unrecognised,
    ];
    for viewer in callers {
        for path in [ROUTE_CARD, ROUTE_CHECK, ROUTE_EVIDENCE, ROUTE_LEDGER] {
            let r = get(&ctx, path, viewer.clone(), &[("id", AGENTS_CHECK)]);
            assert_eq!(status_of(&r), 403, "{} on {path}: {}", viewer.label(), r.body);
            assert!(!r.body.contains(SALES), "{}", r.body);
        }
    }
}

/// T-ROLE-11: a GET on each POST route is 405, in the handler and in the
/// route table (before any auth).
#[test]
fn t_role_11_get_on_every_compliance_post_route_is_405() {
    let e = Env::with_run();
    let ctx = e.ctx();
    for path in POST_ROUTES {
        let r = get(&ctx, path, Viewer::OwnerToken, &[]);
        assert_eq!(status_of(&r), 405, "{path}: {}", r.body);
        assert!(crate::routes::route_policy::get_refused_params(path, &HashMap::new()), "{path}: the table refuses a GET");
    }
    for path in [ROUTE_CARD, ROUTE_CHECK, ROUTE_EVIDENCE, ROUTE_RUNS] {
        assert!(!crate::routes::route_policy::get_refused_params(path, &HashMap::new()), "{path} is a read");
        let r = handle_with(&ctx, path, Viewer::OwnerToken, true, b"{}", &HashMap::new(), "test");
        assert_eq!(status_of(&r), 405, "a POST to the read {path}: {}", r.body);
    }
}

/// T-ROLE-12, T-ROLE-13: a server-level check or evidence id is a 404 for a
/// Member and an agent, with the same body as an unknown id: no title,
/// status, time or facts.
#[test]
fn t_role_12_13_server_level_ids_are_404_like_unknown_ids() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let server_ev = e.evidence_of("encryption.fixture");
    for viewer in [member(), agent(WS_SALES), shell(WS_SALES)] {
        let unknown = get(&ctx, ROUTE_CHECK, viewer.clone(), &[("id", "encryption.no_such_check")]);
        let hidden = get(&ctx, ROUTE_CHECK, viewer.clone(), &[("id", SERVER_CHECK)]);
        assert_eq!(status_of(&hidden), 404, "{}", hidden.body);
        assert_eq!((hidden.status, hidden.body.clone()), (unknown.status, unknown.body.clone()));
        assert!(!hidden.body.contains("firewall"), "{}", hidden.body);
        let unknown = get(&ctx, ROUTE_EVIDENCE, viewer.clone(), &[("id", "ev_no_such_item")]);
        let hidden = get(&ctx, ROUTE_EVIDENCE, viewer.clone(), &[("id", server_ev.as_str())]);
        assert_eq!(status_of(&hidden), 404, "{}", hidden.body);
        assert_eq!((hidden.status, hidden.body.clone()), (unknown.status, unknown.body.clone()));
    }
    // The Owner reads both.
    let r = get(&ctx, ROUTE_CHECK, Viewer::OwnerToken, &[("id", SERVER_CHECK)]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let r = get(&ctx, ROUTE_EVIDENCE, admin(), &[("id", server_ev.as_str()), ("raw", "1")]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert!(v["raw"].as_str().expect("raw for an Admin").contains("nft input policy"), "{}", r.body);
    assert!(v["facts"]["lines"].is_array(), "{}", r.body);
}

/// T-ROLE-14: own lines lose weak-spot detail; the server line is left out;
/// a check the filter empties is left out, never shown as a pass.
#[test]
fn t_role_14_own_lines_have_no_weak_spot_detail() {
    let e = Env::with_run();
    let ctx = e.ctx();
    for viewer in [member(), agent(WS_SALES)] {
        let r = get(&ctx, ROUTE_CHECK, viewer.clone(), &[("id", AGENTS_CHECK)]);
        assert_eq!(status_of(&r), 200, "{}", r.body);
        let v = json_of(&r);
        assert_eq!(v["status"], "gap");
        assert_eq!(v["reason"], own_line(Status::Gap).0);
        assert_eq!(v["fix"], own_line(Status::Gap).1.expect("a gap has a fix"));
        let items = v["items"].as_array().expect("items");
        assert_eq!(items.len(), 1, "{}", r.body);
        assert_eq!(items[0]["reason"], own_line(Status::Gap).0);
        assert_no_weak_spots(&r.body);
        let card = json_of(&get(&ctx, ROUTE_CARD, viewer, &[]));
        assert!(!check_ids(&card).contains(&SERVER_CHECK.to_string()), "an emptied check is left out: {card}");
        assert!(card["areas"].as_array().expect("areas").iter().all(|a| a["area"] != "encryption"), "{card}");
    }
}

/// T-ROLE-15: a shell tab started at a workspace root sees exactly what that
/// workspace's agent sees; a tab with no workspace is refused with the same
/// body as an unknown passport; no tab is the Owner.
#[test]
fn t_role_15_shell_tabs_see_their_workspace_or_nothing() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let tab = json_of(&get(&ctx, ROUTE_CARD, shell(WS_SALES), &[]));
    let agent_view = json_of(&get(&ctx, ROUTE_CARD, agent(WS_SALES), &[]));
    assert_eq!(tab["areas"], agent_view["areas"]);
    assert_eq!(tab["summary"], agent_view["summary"]);
    assert_eq!(tab["viewer"], json!({ "role": "agent", "scope": "own" }));
    let unknown = get(&ctx, ROUTE_CARD, Viewer::Unrecognised, &[]);
    for viewer in [shell(""), shell("  "), agent("")] {
        let r = get(&ctx, ROUTE_CARD, viewer, &[]);
        assert_eq!((r.status, r.body.clone()), (unknown.status, unknown.body.clone()));
    }
    for path in [ROUTE_RUN, ROUTE_SETTINGS, ROUTE_PURGE] {
        let r = post(&ctx, path, shell(WS_SALES), json!({}));
        assert_eq!(status_of(&r), 403, "{path}: a shell tab is never the Owner: {}", r.body);
    }
}

/// Steward note (T-ROLE-15 over the wire): a real shell-tab passport (a
/// live session K2 recorded as a person's shell tab, its passport minted for
/// the sales workspace) goes through `viewer_from_tcp` and the classifier:
/// it reads as that workspace's shell tab and sees what the sales agent
/// sees; off the three reads it is a passport off its verbs; a tab
/// with no workspace is refused like an unknown credential.
#[cfg(unix)]
#[test]
fn a_real_shell_tab_passport_goes_through_the_classifier() {
    use k2_core::session::SessionId;
    use k2_core::terminal::{DaemonPtyConfig, LabelSource};
    let e = Env::with_run();
    let ctx = e.ctx();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
    let _enter = rt.enter();
    let spawn = || {
        k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
            session_id: SessionId::new(),
            cols: 80,
            rows: 24,
            cwd: Some(std::path::PathBuf::from("/tmp")),
            program: Some("bash".to_string()),
            args: vec!["--norc".to_string(), "--noprofile".to_string()],
            durable_args: None,
            env: Default::default(),
            drain_on_exit: true,
            label: String::new(),
            label_source: LabelSource::Pty,
            sandbox: k2_core::terminal::SandboxSpec::Passthrough,
            cell_uid: None,
            overlay: None,
            survive: false,
            ptyd_meta: None,
            isolation: None,
        })
        .expect("spawn a shell")
    };
    let owner = "the-owner-token";
    let mut keys = Vec::new();
    let mut sessions = Vec::new();
    let mut passport_for = |workspace: &str| {
        let session = spawn();
        crate::session_origin::record(session.session_id, crate::session_origin::SessionOrigin::PersonShellTab);
        let key = format!("tab-shell-{}", uuid::Uuid::new_v4().simple());
        crate::v2_session_map::register(key.clone(), session.clone());
        let passport = crate::session_token::mint_session_token(
            &session.session_id,
            "pane-shell-tab",
            crate::session_token::HookPrincipal { workspace_uuid: workspace.into(), agent_address: "shell-tab".into() },
            crate::session_token::CredMode::ApiKey,
            crate::session_token::Provider::Anthropic,
        );
        keys.push(key);
        sessions.push(session);
        passport
    };
    let tab = passport_for(WS_SALES);
    let loose_tab = passport_for("");
    let q = format!("token={tab}");
    let classified = viewer_from_tcp(ROUTE_CARD, &q, None, owner);
    let bearer = viewer_from_tcp(ROUTE_CARD, "", Some(tab.as_str()), owner);
    let off_verb: Vec<(String, Viewer)> = [ROUTE_RUN, ROUTE_RUNS, ROUTE_SETTINGS, ROUTE_PURGE].iter().map(|p| (p.to_string(), viewer_from_tcp(p, &q, None, owner))).collect();
    let loose = viewer_from_tcp(ROUTE_CARD, &format!("token={loose_tab}"), None, owner);
    for key in &keys {
        crate::v2_session_map::unregister(key);
    }
    for s in &sessions {
        s.kill();
    }
    assert_eq!(classified, shell(WS_SALES), "a person's shell tab, not an agent and never the owner");
    assert_eq!(bearer, shell(WS_SALES), "the same as a bearer");
    let tab_card = json_of(&get(&ctx, ROUTE_CARD, classified, &[]));
    let agent_card = json_of(&get(&ctx, ROUTE_CARD, agent(WS_SALES), &[]));
    assert_eq!(tab_card["viewer"], json!({ "role": "agent", "scope": "own" }));
    assert_eq!((tab_card["areas"].clone(), tab_card["summary"].clone()), (agent_card["areas"].clone(), agent_card["summary"].clone()));
    assert_eq!(item_ids(&tab_card), vec![WS_SALES.to_string()]);
    for (p, v) in off_verb {
        assert_eq!(v, Viewer::PassportOffVerb, "{p}");
    }
    assert_eq!(loose, shell(""), "a tab with no workspace");
    let r = get(&ctx, ROUTE_CARD, loose, &[]);
    let unknown = get(&ctx, ROUTE_CARD, Viewer::Unrecognised, &[]);
    assert_eq!((r.status, r.body.clone()), (unknown.status, unknown.body));
}

/// The source of `fn name(` up to its closing brace at column 0.
fn fn_source(name: &str) -> String {
    let src = include_str!("compliance_routes.rs");
    let start = src.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("fn {name} not found"));
    let end = src[start..].find("\n}\n").map(|e| start + e).unwrap_or_else(|| panic!("fn {name} has no end"));
    src[start..end].to_string()
}

/// T-ROLE-20: the caller match has no wildcard arm and names every caller
/// kind; T-ROLE-28: nothing in the filter reads an agent's switches, so an
/// Admin-tier switch can never widen a passport's view.
#[test]
fn t_role_20_28_the_compliance_filter_names_every_caller_and_reads_no_switch() {
    let body = fn_source("scope_for");
    assert!(!body.contains("_ =>") && !body.contains("_ if"), "scope_for must not have a wildcard arm:\n{body}");
    for kind in [
        "Viewer::OwnerToken",
        "Role::Owner",
        "Role::Admin",
        "Role::Member",
        "Role::VoiceChat",
        "Viewer::Agent",
        "Viewer::Shell",
        "Viewer::AppPass",
        "Viewer::ApiKey",
        "Viewer::ApiPassport",
        "Viewer::RemoteGrant",
        "Viewer::PassportOffVerb",
        "Viewer::Unrecognised",
    ] {
        assert!(body.contains(kind), "scope_for must place {kind}");
    }
    let src = include_str!("compliance_routes.rs");
    let prod = src.split("#[cfg(test)]").next().expect("source");
    assert!(!prod.contains("agents_can_"), "the role filter reads no agent switch");
    // The same passport sees the same lines whatever else is true of it:
    // the scope is only its workspace id.
    assert_eq!(scope_for(&agent(WS_SALES)).ok(), Some(Scope::Workspace { workspace_id: WS_SALES.into() }));
}

/// T-ROLE-21: an agent passport is refused on run, runs, settings and purge:
/// the exact paths, with a query string, and longer paths; only the three
/// reads are agent verbs (exact).
#[test]
fn t_role_21_compliance_agent_denylist_exact_query_and_prefix_forms() {
    let e = Env::with_run();
    let ctx = e.ctx();
    for path in AGENT_ROUTES {
        assert!(crate::session_token::is_agent_verb(path), "{path}");
        assert!(!crate::session_token::is_agent_verb(&format!("{path}/x")), "{path}/x");
    }
    let denied = [ROUTE_RUN, ROUTE_RUNS, ROUTE_SETTINGS, ROUTE_PURGE];
    let mut forms = Vec::new();
    for p in denied {
        forms.push(p.to_string());
        forms.push(format!("{p}?id=x"));
        forms.push(format!("{p}/x"));
    }
    forms.push(format!("{ROUTE_CHECK}/run"));
    forms.push("/cli/compliance/".to_string());
    for f in &forms {
        assert!(!crate::session_token::is_agent_verb(f), "{f} must not be an agent verb");
    }
    // Over TCP a passport on those paths is a passport off its verbs.
    let passport = crate::session_token::mint_session_token(
        &k2_core::session::SessionId::new(),
        "pane-compliance",
        crate::session_token::HookPrincipal { workspace_uuid: WS_SALES.into(), agent_address: SALES.into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    );
    let q = format!("token={passport}");
    assert_eq!(viewer_from_tcp(ROUTE_CARD, &q, None, "the-owner-token"), agent(WS_SALES));
    for p in denied {
        let v = viewer_from_tcp(p, &q, None, "the-owner-token");
        assert_eq!(v, Viewer::PassportOffVerb, "{p}");
        let r = handle_with(&ctx, p, v, p != ROUTE_RUNS, b"{}", &HashMap::new(), "test");
        assert_eq!(status_of(&r), 403, "{p}: {}", r.body);
        // Even classified as an agent, the handler refuses it.
        let r = handle_with(&ctx, p, agent(WS_SALES), p != ROUTE_RUNS, b"{}", &HashMap::new(), "test");
        assert_eq!(status_of(&r), 403, "{p}: {}", r.body);
    }
    // The other credentials classify as themselves.
    assert_eq!(viewer_from_tcp(ROUTE_CARD, "token=the-owner-token", None, "the-owner-token"), Viewer::OwnerToken);
    assert_eq!(viewer_from_tcp(ROUTE_CARD, "", Some("k2sk_abc"), "the-owner-token"), Viewer::ApiKey);
    assert_eq!(viewer_from_tcp(ROUTE_CARD, "token=k2rs_abc", None, "the-owner-token"), Viewer::RemoteGrant);
    assert_eq!(viewer_from_tcp(ROUTE_CARD, "token=k2skn_abc", None, "the-owner-token"), Viewer::AppPass);
    assert_eq!(viewer_from_tcp(ROUTE_CARD, "token=not-a-thing", None, "the-owner-token"), Viewer::Unrecognised);
    assert_eq!(viewer_from_tcp(ROUTE_CARD, "", None, "the-owner-token"), Viewer::Unrecognised);
}

/// The policy rows: exact paths, the §5.1 floors.
#[test]
fn compliance_policy_rows_have_the_pack_floors() {
    use crate::routes::route_policy::{lookup, Floor};
    for p in [ROUTE_CARD, ROUTE_CHECK, ROUTE_EVIDENCE, ROUTE_LEDGER, ROUTE_AUDITORS, ROUTE_DEVICES] {
        let r = lookup(p).unwrap_or_else(|| panic!("{p} has no row"));
        assert_eq!((r.get, r.post), (Some(Floor::Member), None), "{p}");
    }
    let r = lookup(ROUTE_RUNS).expect("runs row");
    assert_eq!((r.get, r.post), (Some(Floor::Admin), None));
    let r = lookup(ROUTE_RUN).expect("run row");
    assert_eq!((r.get, r.post), (None, Some(Floor::Admin)));
    for p in [ROUTE_SETTINGS, ROUTE_PURGE] {
        let r = lookup(p).expect("row");
        assert_eq!((r.get, r.post), (None, Some(Floor::Owner)), "{p}");
    }
    for p in ROUTES {
        assert!(lookup(p).is_some(), "{p}");
    }
    assert!(lookup("/cli/compliance/check/agents.isolation").is_none(), "no path-parameter rows");
}

// ── reads ───────────────────────────────────────────────────────────────

#[test]
fn compliance_card_filters_and_not_available_views() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let v = json_of(&get(&ctx, ROUTE_CARD, admin(), &[("area", "agents")]));
    assert_eq!(check_ids(&v), vec![AGENTS_CHECK.to_string()]);
    let v = json_of(&get(&ctx, ROUTE_CARD, admin(), &[("status", "pass")]));
    assert!(check_ids(&v).is_empty(), "{v}");
    assert_eq!(status_of(&get(&ctx, ROUTE_CARD, admin(), &[("status", "n/a")])), 400);
    assert_eq!(status_of(&get(&ctx, ROUTE_CARD, admin(), &[("area", "orgs")])), 400);
    assert_eq!(status_of(&get(&ctx, ROUTE_CHECK, admin(), &[])), 400);
    for path in [ROUTE_LEDGER, ROUTE_AUDITORS, ROUTE_DEVICES] {
        for viewer in [Viewer::OwnerToken, admin(), member()] {
            let r = get(&ctx, path, viewer, &[]);
            assert_eq!(json_of(&r), json!({ "available": false }), "{path}");
        }
        assert_eq!(status_of(&get(&ctx, path, agent(WS_SALES), &[])), 403, "{path}");
    }
}

/// Off by default: with no store every check reads "haven't run yet", the
/// card says `enabled: false`, and reading creates nothing.
#[test]
fn compliance_card_while_off_reads_without_creating_the_store() {
    let e = Env::new();
    let ctx = e.ctx();
    let r = get(&ctx, ROUTE_CARD, admin(), &[]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["enabled"], false);
    assert_eq!(v["lastRun"], Value::Null);
    assert_eq!(v["summary"], json!({ "pass": 0, "gap": 0, "unknown": 2 }));
    assert!(!e.engine.env().store_root.exists(), "reading never creates ~/.k2/compliance");
    let r = get(&ctx, ROUTE_RUNS, admin(), &[]);
    assert_eq!(json_of(&r), json!({ "runs": [] }));
    assert!(!e.engine.env().store_root.exists());
}

// ── run ─────────────────────────────────────────────────────────────────

/// §1.4: while off, a run is on demand and saves nothing, whatever
/// `persist` says; the answer carries the card.
#[test]
fn compliance_ephemeral_run_persists_nothing() {
    let e = Env::new();
    let ctx = e.ctx();
    for body in [json!({ "persist": false }), json!({}), json!({ "persist": true })] {
        let r = post(&ctx, ROUTE_RUN, admin(), body.clone());
        assert_eq!(status_of(&r), 200, "{body}: {}", r.body);
        let v = json_of(&r);
        assert_eq!(v["persisted"], false, "{body}");
        assert_eq!(v["card"]["enabled"], false);
        assert_eq!(v["card"]["lastRun"]["persisted"], false);
        assert_eq!(v["card"]["lastRun"]["collectorsTotal"], 2);
        assert_eq!(check_ids(&v["card"]).len(), 2, "{}", r.body);
        assert_eq!(v["card"]["summary"], json!({ "pass": 0, "gap": 2, "unknown": 0 }));
        assert!(!e.engine.env().store_root.exists(), "{body}: nothing written to ~/.k2/compliance");
    }
    // One check only.
    let r = post(&ctx, ROUTE_RUN, Viewer::OwnerToken, json!({ "check": SERVER_CHECK, "persist": false }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert_eq!(json_of(&r)["scope"], SERVER_CHECK);
    let r = post(&ctx, ROUTE_RUN, admin(), json!({ "check": "no.such_check" }));
    assert_eq!(status_of(&r), 404, "{}", r.body);
    let r = post(&ctx, ROUTE_RUN, admin(), json!({ "extra": 1 }));
    assert_eq!(status_of(&r), 400, "{}", r.body);
    assert!(!e.engine.env().store_root.exists());
}

/// While on, a run is saved and answers 202 with its id; `persist: false`
/// still asks for an on-demand run.
#[test]
fn compliance_saved_run_answers_202_and_is_logged() {
    let e = Env::new();
    set_enabled(true);
    let ctx = e.ctx();
    let r = post(&ctx, ROUTE_RUN, admin(), json!({}));
    assert_eq!(status_of(&r), 202, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["persisted"], true);
    assert_eq!(v["state"], "running");
    let id = v["runId"].as_str().expect("runId").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while e.engine.running_run_id().is_some() {
        assert!(std::time::Instant::now() < deadline, "the run didn't finish");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let runs = json_of(&get(&ctx, ROUTE_RUNS, Viewer::OwnerToken, &[]));
    assert_eq!(runs["runs"][0]["runId"], id.as_str());
    assert_eq!(runs["runs"][0]["triggeredBy"], "login:admin-one");
    let r = post(&ctx, ROUTE_RUN, admin(), json!({ "persist": false }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert_eq!(json_of(&r)["persisted"], false);
    assert_eq!(json_of(&get(&ctx, ROUTE_RUNS, admin(), &[]))["runs"].as_array().expect("runs").len(), 1, "the on-demand run isn't logged");
}

// ── the Owner's setting ─────────────────────────────────────────────────

fn setting_lines() -> Vec<(String, String)> {
    k2_core::auth_audit::read_all()
        .expect("the audit log")
        .into_iter()
        .filter(|l| l["event"] == SETTING_EVENT)
        .map(|l| (l["user"].as_str().expect("user").to_string(), l["outcome"].as_str().expect("outcome").to_string()))
        .collect()
}

/// §1.4: only the Owner turns compliance on or off and sets its days; each
/// change is one `compliance-setting` line. An Owner login does it as
/// itself; bad input is a 400 before any check.
#[test]
fn compliance_setting_is_owner_only_and_audited() {
    let e = Env::new();
    let ctx = e.ctx();
    for viewer in [admin(), member(), agent(WS_SALES), shell(WS_SALES), Viewer::ApiKey, Viewer::PassportOffVerb] {
        let label = viewer.label();
        let r = post(&ctx, ROUTE_SETTINGS, viewer, json!({ "enabled": true }));
        assert_eq!(status_of(&r), 403, "{label}: {}", r.body);
        assert!(!k2_core::app_settings::load().compliance.enabled, "{label} turned compliance on");
    }
    let r = post(&ctx, ROUTE_SETTINGS, admin(), json!({ "enabled": true }));
    let hint = json_of(&r)["error"]["hint"].as_str().expect("a hint").to_string();
    assert!(hint.ends_with(&format!("a terminal outside {}", k2_core::brand::PRODUCT_NAME)), "{hint}");
    assert_eq!(status_of(&post(&ctx, ROUTE_SETTINGS, Viewer::Unrecognised, json!({ "enabled": true }))), 403);
    assert!(setting_lines().iter().all(|(_, o)| o.starts_with("refused")), "{:?}", setting_lines());
    let r = post(&ctx, ROUTE_SETTINGS, owner_login(), json!({ "enabled": true }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert_eq!(json_of(&r)["enabled"], true);
    assert!(k2_core::app_settings::load().compliance.enabled);
    assert!(
        setting_lines().contains(&("login:owner-one".to_string(), "ok enabled false -> true".to_string())),
        "{:?}",
        setting_lines()
    );
    let r = post(&ctx, ROUTE_SETTINGS, owner_login(), json!({ "retentionDays": 400, "osPatchDays": 7 }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let s = k2_core::app_settings::load().compliance;
    assert_eq!((s.enabled, s.retention_days, s.os_patch_days), (true, 400, 7));
    // Unchanged: no line.
    let n = setting_lines().len();
    assert_eq!(json_of(&post(&ctx, ROUTE_SETTINGS, owner_login(), json!({ "enabled": true })))["changed"], false);
    assert_eq!(setting_lines().len(), n);
    // Bad input changes nothing, and the owner token gets its 400 before
    // any check.
    for viewer in [owner_login(), Viewer::OwnerToken] {
        for body in [
            json!({ "retentionDays": 10 }),
            json!({ "osPatchDays": 0 }),
            json!({ "enabled": "yes" }),
            json!({ "other": 1 }),
            json!({}),
            json!({ "confirmToken": "k2vc_x" }),
            json!({ "enabled": true, "confirmToken": 7 }),
        ] {
            let r = post(&ctx, ROUTE_SETTINGS, viewer.clone(), body.clone());
            assert_eq!(status_of(&r), 400, "{} {body}: {}", viewer.label(), r.body);
        }
    }
    let s = k2_core::app_settings::load().compliance;
    assert_eq!((s.enabled, s.retention_days, s.os_patch_days), (true, 400, 7));
}

/// Steward F-2: the owner token changes the setting only after this
/// computer's own user check (`owner_login_gate`, kind
/// `compliance-setting`, bound to the exact change). Without it the answer
/// is exactly the gate's 403 and nothing changes; a token minted for
/// another change is refused; with the check it goes through and is
/// audited as `owner-token+presence`.
#[test]
fn compliance_setting_with_the_owner_token_takes_this_computers_check() {
    let e = Env::new();
    let ctx = e.ctx();
    let change = |v: Value| setting_change(v.as_object().expect("an object"));
    assert_eq!(change(json!({ "retentionDays": 365, "enabled": false })), "enabled=false,retentionDays=365");
    assert_eq!(change(json!({ "retentionDays": 400, "osPatchDays": 7, "enabled": true })), "enabled=true,osPatchDays=7,retentionDays=400");
    assert_eq!(presence::compliance_setting_pairs("retentionDays=365,enabled=false"), Ok("enabled=false,retentionDays=365".to_string()));
    assert_eq!(presence::compliance_setting_pairs(&change(json!({ "osPatchDays": 7, "enabled": true }))).as_deref(), Ok("enabled=true,osPatchDays=7"));

    // No check on this computer and no token: the gate's own refusal.
    let body = json!({ "retentionDays": 400, "enabled": true });
    let r = post(&ctx, ROUTE_SETTINGS, Viewer::OwnerToken, body.clone());
    let gate = crate::connect_users_routes::owner_login_gate(presence::COMPLIANCE_SETTING, "retentionDays=400,enabled=true", None).expect_err("no check here");
    assert_eq!(status_of(&r), 403, "{}", r.body);
    assert_eq!((r.status, r.content_type, r.body.clone()), (gate.status, gate.content_type, gate.body.clone()), "exactly the gate's answer");
    let v = json_of(&r);
    assert_eq!(v["error"]["code"], presence::CODE);
    assert_eq!(v["confirm"], json!({ "action": presence::OWNER_LOGIN, "secretId": "compliance-setting:enabled=true,retentionDays=400" }));
    assert_eq!(k2_core::app_settings::load().compliance, ComplianceSettings::default(), "nothing changed");
    assert_eq!(
        setting_lines(),
        vec![("owner-token".to_string(), "refused: vault_presence_required compliance-setting:enabled=true,retentionDays=400".to_string())]
    );

    // A token from this computer's check is bound to the exact change.
    let vault = crate::vault::ensure_test_vault();
    let token_for = |binding: &str| vault.confirm.mint(presence::OWNER_LOGIN, Some(binding), "owner", presence::TERMINAL);
    let mut with_token = body.clone();
    with_token["confirmToken"] = json!(token_for("compliance-setting:enabled=true,retentionDays=401"));
    let r = post(&ctx, ROUTE_SETTINGS, Viewer::OwnerToken, with_token);
    assert_eq!((status_of(&r), json_of(&r)["error"]["code"].clone()), (403, json!(presence::CODE)), "{}", r.body);
    assert_eq!(k2_core::app_settings::load().compliance, ComplianceSettings::default(), "nothing changed");
    let mut with_token = body.clone();
    with_token["confirmToken"] = json!(token_for("compliance-setting:enabled=true,retentionDays=400"));
    let r = post(&ctx, ROUTE_SETTINGS, Viewer::OwnerToken, with_token);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let s = k2_core::app_settings::load().compliance;
    assert_eq!((s.enabled, s.retention_days), (true, 400));
    assert_eq!(
        setting_lines().last(),
        Some(&("owner-token+presence".to_string(), "ok enabled false -> true, retentionDays 365 -> 400".to_string()))
    );

    // This computer's prompt, approved: through, audited as
    // owner-token+presence, and the prompt names the change.
    let _p = Presence::approving();
    let r = post(&ctx, ROUTE_SETTINGS, Viewer::OwnerToken, json!({ "enabled": false, "retentionDays": 365 }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert_eq!(k2_core::app_settings::load().compliance, ComplianceSettings::default());
    assert_eq!(
        seam::last_prompt().as_deref(),
        Some(format!("change the compliance settings: enabled=false,retentionDays=365{}", presence::ASKED_BY_OWNER_KEY).as_str())
    );
    assert_eq!(
        setting_lines().last(),
        Some(&("owner-token+presence".to_string(), "ok enabled true -> false, retentionDays 400 -> 365".to_string()))
    );
    assert!(setting_lines().iter().all(|(u, o)| u != "owner-token" || o.starts_with("refused: ")), "the owner token's changes all read owner-token+presence: {:?}", setting_lines());
}

/// §1.4: the scheduler doesn't run by default, starts when the Owner turns
/// compliance on and stops when it's turned off.
#[test]
fn compliance_setting_starts_and_stops_the_scheduler() {
    let e = Env::new();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("a runtime");
    let sched = Scheduler::new(Arc::clone(&e.engine), rt.handle().clone());
    sched.apply(&k2_core::app_settings::load().compliance);
    assert!(!sched.is_running(), "off by default");
    assert!(!e.engine.env().store_root.exists(), "nothing written while off");
    let ctx = Ctx { engine: &e.engine, scheduler: Some(&sched), vault: None };
    assert_eq!(status_of(&post(&ctx, ROUTE_SETTINGS, owner_login(), json!({ "enabled": true }))), 200);
    assert!(sched.is_running(), "turning on starts the scheduler");
    assert_eq!(status_of(&post(&ctx, ROUTE_SETTINGS, owner_login(), json!({ "enabled": false }))), 200);
    assert!(!sched.is_running(), "turning off stops it");
}

/// A fresh box (no settings file): the daemon's own boot wiring (the real
/// engine, the R0 collectors, the boot scheduler) leaves compliance off.
/// Nothing runs and nothing is written: no `~/.k2/compliance`, no
/// `compliance.db` anywhere under HOME, the card is all "haven't run yet"
/// and the run list is empty.
#[test]
fn compliance_fresh_box_is_off_and_collects_nothing() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let k2_home = k2_core::paths::k2_home();
    let home = k2_home.parent().expect("HOME above .k2").to_path_buf();
    assert!(!k2_home.join("settings.json").exists(), "a fresh box has no settings file");
    assert!(!k2_core::app_settings::load().compliance.enabled, "off by default");
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("a runtime");
    let engine = Arc::new(Engine::new(run_env(), compliance_collectors()));
    let sched = boot_scheduler(Arc::clone(&engine), rt.handle().clone());
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!sched.is_running(), "no scheduler on a fresh box");
    assert!(!engine.enabled());
    assert!(engine.last_full_run_finished().expect("q").is_none(), "no run");
    let ctx = Ctx { engine: &engine, scheduler: Some(&sched), vault: None };
    let r = get(&ctx, ROUTE_CARD, admin(), &[]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["enabled"], false);
    assert_eq!(v["lastRun"], Value::Null);
    assert_eq!(v["summary"]["pass"], 0);
    assert_eq!(v["summary"]["gap"], 0);
    assert_eq!(json_of(&get(&ctx, ROUTE_RUNS, admin(), &[])), json!({ "runs": [] }));
    assert!(!engine.env().store_root.exists(), "no ~/.k2/compliance");
    fn any_db(dir: &std::path::Path) -> Option<std::path::PathBuf> {
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(k2_core::compliance::store::DB_FILE)) {
                return Some(p);
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if let Some(f) = any_db(&p) {
                    return Some(f);
                }
            }
        }
        None
    }
    assert_eq!(any_db(&home), None, "no compliance.db (or -wal, -shm) under HOME");
}

/// The owner split rule, every case through [`split_from`].
#[test]
fn compliance_owner_split_rule_cases() {
    use ClaimRead::*;
    let f = |marker, claim, seen_before, logins_used| split_from(SplitFacts { marker, claim, seen_before, record_unreadable: false, logins_used });
    // A store that reads as never claimed: self-hosted.
    let s = f(false, Unclaimed, false, false);
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::SelfHosted, false, None));
    // The marker, or the claim record: hosted, whatever else.
    for claim in [Unclaimed, Claimed, StoreMissing, StoreUnreadable] {
        let s = f(true, claim, false, true);
        assert_eq!((s.mode, s.unknown), (OwnerMode::Hosted, false), "the marker with {claim:?}");
    }
    assert_eq!(f(false, Claimed, false, false).mode, OwnerMode::Hosted, "claimed, marker removed");
    // Unreadable: hosted, with its note.
    let s = f(false, StoreUnreadable, false, false);
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_STORE_UNREADABLE)));
    // Missing and seen by a run: hosted.
    let s = f(false, StoreMissing, true, true);
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_STORE_MISSING)));
    // Missing, and the record of earlier checks can't be read: hosted, with
    // its own note, even with logins in the log (fail closed, S1).
    for logins_used in [false, true] {
        let s = split_from(SplitFacts { marker: false, claim: StoreMissing, seen_before: false, record_unreadable: true, logins_used });
        assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_RECORD_UNREADABLE)));
    }
    // Missing, unseen, logins used: unknown, read as hosted for every claim.
    let s = f(false, StoreMissing, false, true);
    assert_eq!((s.mode, s.unknown, s.note, s.wire()), (OwnerMode::Hosted, true, Some(CLAIM_STORE_MISSING_LOGINS), "unknown"));
    // Missing, unseen, no sign: no logins yet.
    let s = f(false, StoreMissing, false, false);
    assert_eq!((s.mode, s.unknown, s.note, s.wire()), (OwnerMode::SelfHosted, false, Some(NO_LOGINS_YET), "self"));
    // What each run records.
    assert_eq!((f(false, Claimed, false, false).store_seen, f(false, Claimed, false, false).claim_seen), (Some(true), Some(true)));
    assert_eq!((f(false, Unclaimed, false, false).store_seen, f(false, Unclaimed, false, false).claim_seen), (Some(true), Some(false)));
    assert_eq!(f(false, StoreMissing, false, false).store_seen, Some(false));
}

/// A test home's login store: there, and never claimed.
fn empty_user_store() {
    std::fs::write(k2_core::connect_users::store_path(), "{}").expect("the login store");
}

/// A sign-in by a login, in the sign-in log.
fn a_login_in_the_audit_log() {
    k2_core::auth_audit::try_record(&k2_core::auth_audit::AuditEvent::new("login", "alice", "ok", "loopback", "127.0.0.1", "web")).expect("an audit line");
}

fn split_card(e: &Engine) -> Value {
    card_json(e, &Scope::Server { role: ViewerRole::Owner }, &[], &e.env().owner_split(), Value::Null, k2_core::compliance::now_ms())
}

/// The card route reads the owner split once (Steward SHOULD, 0.46.20):
/// the card's checks, its `ownerSplit` and its note all come from that one
/// read. The split here changes between reads, as when the login store is
/// deleted mid-request: a second read would label the card "hosted" while
/// its checks were built "unknown". Bite `cardsplit` fails it.
#[test]
fn compliance_the_card_reads_the_owner_split_once() {
    use std::sync::atomic::AtomicUsize;
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let reads = Arc::new(AtomicUsize::new(0));
    let mut env = run_env();
    let count = Arc::clone(&reads);
    env.owner_split_now = Some(Arc::new(move || {
        let n = count.fetch_add(1, Ordering::SeqCst);
        let unknown = n == 0;
        OwnerSplit { mode: OwnerMode::Hosted, unknown, note: unknown.then_some(CLAIM_STORE_MISSING_LOGINS), store_seen: Some(false), claim_seen: Some(false) }
    }));
    let engine = Arc::new(Engine::new(env, compliance_collectors()));
    let ctx = Ctx { engine: &engine, scheduler: None, vault: None };
    let r = get(&ctx, ROUTE_CARD, admin(), &[]);
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert_eq!(reads.load(Ordering::SeqCst), 1, "one read of the owner split per card");
    let v = json_of(&r);
    assert_eq!(v["ownerSplit"], "unknown", "the label is the read the checks used");
    assert_eq!(v["ownerSplitNote"], CLAIM_STORE_MISSING_LOGINS);
}

/// Case: a fresh box (no login store, no compliance store, no sign-in
/// log): no logins yet, self-hosted with the note, and the gap named in
/// `notCovered`.
#[test]
fn compliance_split_a_fresh_box_reads_no_logins_yet() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::SelfHosted, false, Some(NO_LOGINS_YET)));
    let v = split_card(&Engine::new(run_env(), Vec::new()));
    assert_eq!(v["ownerSplit"], "self");
    assert_eq!(v["ownerSplitNote"], NO_LOGINS_YET);
    assert_eq!(v["notCovered"], json!([OWNER_SPLIT_NOT_COVERED, OWNER_SPLIT_NOT_COVERED_OLD_STORE]));
}

/// Case: the store deleted after a run that saw it: hosted. The run
/// recorded `store_seen` itself (through the daemon's live split), and the
/// engine made before the deletion reads it now.
#[test]
fn compliance_split_a_store_deleted_after_a_run_that_saw_it_reads_hosted() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::app_settings::update(json!({ "compliance": { "enabled": true } })).expect("on");
    empty_user_store();
    let engine = Engine::new(run_env(), Vec::new());
    engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("a run");
    assert_eq!(cc::store::runs_saw_login_store(&k2_core::compliance::default_root()), Some(cc::store::RunsSaw::Seen), "the run recorded it");
    std::fs::remove_file(k2_core::connect_users::store_path()).expect("delete the store");
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_STORE_MISSING)));
    let v = split_card(&engine);
    assert_eq!(v["ownerSplit"], "hosted");
    assert_eq!(v["ownerSplitNote"], CLAIM_STORE_MISSING);
}

/// Case: the store and compliance.db deleted, with login lines in the
/// sign-in log: unknown. No claim needs "self-hosted" (the split's mode is
/// hosted), and the card says unknown.
#[test]
fn compliance_split_store_and_compliance_db_gone_with_logins_in_the_log_reads_unknown() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    a_login_in_the_audit_log();
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, true, Some(CLAIM_STORE_MISSING_LOGINS)));
    let v = split_card(&Engine::new(run_env(), Vec::new()));
    assert_eq!(v["ownerSplit"], "unknown");
    assert_eq!(v["ownerSplitNote"], CLAIM_STORE_MISSING_LOGINS);
}

/// A failed sign-in (whatever name was typed) and the owner token's own
/// lines are no sign that a login was used.
#[test]
fn compliance_split_failed_signins_and_the_owner_token_are_no_sign_of_a_login() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::auth_audit::try_record(&k2_core::auth_audit::AuditEvent::new("login", "mallory", "bad_creds", "lan", "10.0.0.9", "web")).expect("line");
    k2_core::auth_audit::try_record(&k2_core::auth_audit::AuditEvent::new("rotate-token", "owner-token", "ok", "loopback", "-", "api")).expect("line");
    let s = owner_split();
    assert_eq!((s.unknown, s.note), (false, Some(NO_LOGINS_YET)), "no login was used");
}

/// Case: the store, compliance.db and the sign-in log all gone (after all
/// three were there): no logins yet. This is the gap `notCovered` names.
#[test]
fn compliance_split_store_db_and_log_all_gone_reads_no_logins_yet_with_the_gap_named() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::app_settings::update(json!({ "compliance": { "enabled": true } })).expect("on");
    empty_user_store();
    let engine = Engine::new(run_env(), Vec::new());
    engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("a run");
    a_login_in_the_audit_log();
    std::fs::remove_file(k2_core::connect_users::store_path()).expect("store");
    std::fs::remove_dir_all(k2_core::compliance::default_root()).expect("compliance store");
    for f in [k2_core::auth_audit::path(), k2_core::auth_audit::rotated_path()] {
        let _ = std::fs::remove_file(f);
    }
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::SelfHosted, false, Some(NO_LOGINS_YET)));
    let v = split_card(&engine);
    assert_eq!(v["ownerSplit"], "self");
    assert_eq!(v["notCovered"], json!([OWNER_SPLIT_NOT_COVERED, OWNER_SPLIT_NOT_COVERED_OLD_STORE]));
}

/// Case: an unreadable store: hosted, whatever the log says.
#[test]
fn compliance_split_an_unreadable_store_reads_hosted() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    std::fs::write(k2_core::connect_users::store_path(), "not json").expect("a broken store");
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_STORE_UNREADABLE)));
    assert_eq!(split_card(&Engine::new(run_env(), Vec::new()))["ownerSplit"], "hosted");
}

/// Case: a folder in the store's place is not a missing store: it can't be
/// read, so hosted, never "no logins yet".
#[test]
fn compliance_split_a_folder_in_the_stores_place_reads_hosted() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    std::fs::create_dir_all(k2_core::connect_users::store_path()).expect("a folder in the store's place");
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_STORE_UNREADABLE)));
}

/// Case: the login store missing and compliance.db there but unreadable:
/// hosted with the note, never "no logins yet" (Steward, 0.46.20).
#[test]
fn compliance_split_store_missing_and_an_unreadable_compliance_db_reads_hosted() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let root = k2_core::compliance::default_root();
    std::fs::create_dir_all(&root).expect("root");
    std::fs::write(root.join(cc::store::DB_FILE), b"not a database at all, just bytes").expect("corrupt");
    assert!(!k2_core::connect_users::store_present(), "no login store");
    let s = owner_split();
    assert_eq!((s.mode, s.unknown, s.note), (OwnerMode::Hosted, false, Some(CLAIM_RECORD_UNREADABLE)));
}

/// M1: a claimed rented server whose marker was removed after the claim
/// reads hosted, and `k2cloud` as its only Owner reads unknown (no named
/// person), never "Owner: k2cloud." and a pass. Before the claim it was
/// self-hosted (no marker in the test root).
#[test]
fn compliance_claimed_server_with_the_marker_removed_reads_hosted() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (marker, _) = crate::first_owner_claim::marker_location();
    assert!(!marker.exists(), "no marker");
    empty_user_store();
    assert_eq!(owner_mode(), OwnerMode::SelfHosted);
    k2_core::connect_users::record_first_owner_claimed("at=1 user=buyer ops=k2cloud account=acct-7").expect("the claim record");
    assert_eq!(owner_mode(), OwnerMode::Hosted);
    assert_eq!(run_env().owner_mode, OwnerMode::Hosted, "the engine gets it");
    let users = cc::collectors::access::Users;
    let facts = json!({ "users": [{ "id": "u_9", "username": "k2cloud", "role": "owner", "disabled": false }] });
    let lines = users.evaluate(&facts, &EvalCtx::new(k2_core::compliance::now_ms()).with_owner_mode(run_env().owner_mode));
    let server = lines.iter().find(|l| l.subject.kind == SubjectKind::Server).expect("the server line");
    assert_eq!(server.status, Status::Unknown, "{}", server.reason);
    assert!(!server.reason.contains("Owner: k2cloud"), "{}", server.reason);
    assert!(lines.iter().all(|l| !l.reason.contains("Alakazam")), "names no provider");
    let ops = lines.iter().find(|l| l.subject.name == "k2cloud").expect("the ops line");
    assert!(ops.reason.starts_with("This server is run by a hosting provider."), "{}", ops.reason);
}

/// M1: a partner's claim writes the same record: with no marker the server
/// reads hosted.
#[test]
fn compliance_partner_claim_record_without_a_marker_reads_hosted() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    empty_user_store();
    assert_eq!(owner_mode(), OwnerMode::SelfHosted);
    k2_core::connect_users::record_first_owner_claimed("at=1 user=buyer ops=site-ops account=partner-acct-3").expect("the partner's claim record");
    assert_eq!(owner_mode(), OwnerMode::Hosted);
}

/// The generic settings write can't change `compliance` (any role, the
/// owner token included).
#[test]
fn compliance_generic_settings_update_cannot_change_compliance() {
    let _e = Env::new();
    use crate::settings_routes::{handle_settings_update_as, SettingsActor};
    for (actor, by) in [(SettingsActor::Owner, "owner-token"), (SettingsActor::Admin, "user:admin-one")] {
        for body in [json!({ "compliance": { "enabled": true } }), json!({ "compliance": { "retentionDays": 400 } }), json!({ "compliance": null })] {
            let r = handle_settings_update_as(body.to_string().as_bytes(), actor, by);
            assert_eq!(status_of(&r), 403, "{by} {body}: {}", r.body);
        }
    }
    let s = k2_core::app_settings::load().compliance;
    assert_eq!(s, ComplianceSettings::default(), "nothing changed");
}

/// Steward F-2: `/cli/settings/reset` (the owner token, no check) leaves
/// `compliance` as it is, on or off, with its days, and writes no
/// `compliance-setting` line; the other settings go back to their defaults.
#[test]
fn compliance_settings_reset_leaves_compliance_alone() {
    let _e = Env::new();
    use crate::settings_routes::{handle_settings_reset_as, SettingsActor};
    k2_core::app_settings::update(json!({ "compliance": { "enabled": true, "retentionDays": 400, "osPatchDays": 7 }, "defaultAgent": "codex" }))
        .expect("set compliance and another key");
    let kept = k2_core::app_settings::load().compliance;
    assert_eq!((kept.enabled, kept.retention_days, kept.os_patch_days), (true, 400, 7));
    let r = handle_settings_reset_as(SettingsActor::Owner, "owner-token");
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let after = k2_core::app_settings::load();
    assert_eq!(after.compliance, kept, "reset keeps compliance unchanged");
    assert_eq!(after.default_agent, k2_core::app_settings::AppSettings::default().default_agent, "the rest is reset");
    assert!(setting_lines().is_empty(), "a reset writes no compliance-setting line: {:?}", setting_lines());
    // Off stays off too.
    set_enabled(false);
    let r = handle_settings_reset_as(SettingsActor::Owner, "owner-token");
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let s = k2_core::app_settings::load().compliance;
    assert_eq!((s.enabled, s.retention_days, s.os_patch_days), (false, 400, 7));
}

// ── purge [Steward] ─────────────────────────────────────────────────────

fn purge_lines() -> Vec<(String, String)> {
    k2_core::auth_audit::read_all()
        .expect("the audit log")
        .into_iter()
        .filter(|l| l["event"] == PURGE_EVENT)
        .map(|l| (l["user"].as_str().expect("user").to_string(), l["outcome"].as_str().expect("outcome").to_string()))
        .collect()
}

/// Ask for a purge of `ids`; its id.
fn ask_purge(ctx: &Ctx, viewer: Viewer, ids: &[&str], note: &str) -> (String, Value) {
    let r = post(ctx, ROUTE_PURGE, viewer, json!({ "evidenceIds": ids, "reasonCode": "typed_password", "note": note }));
    assert_eq!(status_of(&r), 202, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["state"], "awaiting_confirmation");
    assert_eq!(v["confirmAction"], PURGE_CONFIRM_ACTION);
    (v["purgeId"].as_str().expect("purgeId").to_string(), v)
}

fn mint(action: &str, purge_id: &str, stamp: &str) -> String {
    crate::vault::ensure_test_vault().confirm.mint(action, Some(purge_id), stamp, "local-auth")
}

fn has_evidence(e: &Env, id: &str) -> bool {
    e.store().evidence(id).expect("read").is_some()
}

/// T-ROLE-23: an Admin, a Member, an agent and a shell tab can't purge;
/// nothing is deleted and no purge is stored.
#[test]
fn t_role_23_purge_is_refused_below_the_owner() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    for viewer in [admin(), member(), agent(WS_SALES), shell(WS_SALES), Viewer::ApiKey] {
        let label = viewer.label();
        let r = post(&ctx, ROUTE_PURGE, viewer, json!({ "evidenceIds": [ev], "reasonCode": "other" }));
        assert_eq!(status_of(&r), 403, "{label}: {}", r.body);
    }
    assert!(has_evidence(&e, &ev));
    assert!(purge_lines().iter().all(|(_, o)| o.starts_with("refused")), "{:?}", purge_lines());
}

/// T-ROLE-24: the Owner (login and owner token): nothing is deleted until
/// a fresh confirm bound to that purge id; then it is, with the record.
#[test]
fn t_role_24_purge_deletes_only_after_a_fresh_confirm() {
    for (viewer, stamp) in [(owner_login(), "connect:owner-one"), (Viewer::OwnerToken, "owner")] {
        let e = Env::with_run();
        let ctx = e.ctx();
        let ev = e.evidence_of("agents.fixture");
        let (pid, _) = ask_purge(&ctx, viewer.clone(), &[&ev], "found in a record");
        assert!(has_evidence(&e, &ev), "nothing deleted on the request");
        let r = post(&ctx, ROUTE_PURGE, viewer.clone(), json!({ "purgeId": pid }));
        assert_eq!(status_of(&r), 403, "{}", r.body);
        assert_eq!(json_of(&r)["error"]["code"], "vault_confirm_required");
        assert!(has_evidence(&e, &ev));
        assert_eq!(e.store().purge(&pid).expect("read").expect("stored").state, PurgeState::AwaitingConfirmation);
        e.advance_ms(1_000);
        let r = post(&ctx, ROUTE_PURGE, viewer.clone(), json!({ "purgeId": pid, "confirmToken": mint(PURGE_CONFIRM_ACTION, &pid, stamp) }));
        assert_eq!(status_of(&r), 200, "{}", r.body);
        let v = json_of(&r);
        assert_eq!(v["state"], "done");
        assert_eq!(v["evidenceIds"], json!([ev]));
        assert_eq!(v["notReached"], json!(PURGE_NOT_REACHED));
        assert!(!has_evidence(&e, &ev), "deleted after the confirm");
        assert!(has_evidence(&e, &e.evidence_of("encryption.fixture")), "only the stored scope");
        // The check now reads unknown, "removed by a purge".
        let c = json_of(&get(&ctx, ROUTE_CHECK, Viewer::OwnerToken, &[("id", AGENTS_CHECK)]));
        assert_eq!(c["status"], "unknown", "{c}");
    }
}

/// T-ROLE-30: with the vault closed the purge is a 503 at either step, with
/// no Owner-only fallback; nothing is deleted.
#[test]
fn t_role_30_purge_with_the_vault_closed_is_503() {
    let e = Env::with_run();
    let open = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let closed = Ctx { engine: &e.engine, scheduler: None, vault: None };
    let r = post(&closed, ROUTE_PURGE, Viewer::OwnerToken, json!({ "evidenceIds": [ev], "reasonCode": "other" }));
    assert_eq!(status_of(&r), 503, "{}", r.body);
    assert_eq!(json_of(&r)["error"]["code"], "vault_closed");
    let (pid, _) = ask_purge(&open, Viewer::OwnerToken, &[&ev], "");
    let r = post(&closed, ROUTE_PURGE, Viewer::OwnerToken, json!({ "purgeId": pid, "confirmToken": mint(PURGE_CONFIRM_ACTION, &pid, "owner") }));
    assert_eq!(status_of(&r), 503, "{}", r.body);
    assert!(has_evidence(&e, &ev));
    // A field that doesn't belong is the 400 first, vault closed or not.
    let r = post(&closed, ROUTE_PURGE, Viewer::OwnerToken, json!({ "purgeId": pid, "confirmToken": "k2vc_x", "collector": "encryption.fixture" }));
    assert_eq!((status_of(&r), json_of(&r)["error"]["code"].clone()), (400, json!("extra_field")), "{}", r.body);
    let r = post(&closed, ROUTE_PURGE, Viewer::OwnerToken, json!({ "evidenceIds": [ev], "reasonCode": "other", "label": "x" }));
    assert_eq!((status_of(&r), json_of(&r)["error"]["code"].clone()), (400, json!("bad_request")), "{}", r.body);
    assert!(has_evidence(&e, &ev));
}

/// T-ROLE-31: a reused token, an expired one, one bound to another purge
/// id, another action or another person are each refused; nothing deleted.
#[test]
fn t_role_31_purge_confirm_tokens_are_single_use_and_bound() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let other_ev = e.evidence_of("encryption.fixture");
    let (pid, _) = ask_purge(&ctx, Viewer::OwnerToken, &[&ev], "");
    let (other_pid, _) = ask_purge(&ctx, Viewer::OwnerToken, &[&other_ev], "");
    let confirm = |token: String| post(&ctx, ROUTE_PURGE, Viewer::OwnerToken, json!({ "purgeId": pid, "confirmToken": token }));
    for (why, token) in [
        ("another purge id", mint(PURGE_CONFIRM_ACTION, &other_pid, "owner")),
        ("another action", mint("reveal", &pid, "owner")),
        ("another person", mint(PURGE_CONFIRM_ACTION, &pid, "connect:owner-one")),
        ("not a token", "k2vc_nothing".to_string()),
    ] {
        let r = confirm(token);
        assert_eq!(status_of(&r), 403, "{why}: {}", r.body);
        assert!(has_evidence(&e, &ev), "{why}");
    }
    let t = mint(PURGE_CONFIRM_ACTION, &pid, "owner");
    crate::vault::ensure_test_vault().confirm.expire_all();
    assert_eq!(status_of(&confirm(t)), 403, "older than 60 s");
    assert!(has_evidence(&e, &ev));
    let t = mint(PURGE_CONFIRM_ACTION, &pid, "owner");
    assert_eq!(status_of(&confirm(t.clone())), 200);
    assert!(!has_evidence(&e, &ev));
    assert_eq!(status_of(&confirm(t)), 403, "single use");
    assert!(has_evidence(&e, &other_ev), "the other purge is still waiting");
}

/// T-ROLE-32: a purge left unconfirmed past 10 minutes ends `expired`,
/// deletes nothing, and a later confirm (or a confirm sheet) is refused.
#[test]
fn t_role_32_unconfirmed_purges_expire() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let (pid, _) = ask_purge(&ctx, Viewer::OwnerToken, &[&ev], "");
    e.advance_ms(k2_core::compliance::store::PURGE_TTL_MS + 1_000);
    let now = (e.engine.env().now)();
    assert!(confirm_reason_at(&e.engine.env().store_root, now, Some(&pid)).is_err(), "no confirm sheet for an expired purge");
    let r = post(&ctx, ROUTE_PURGE, Viewer::OwnerToken, json!({ "purgeId": pid, "confirmToken": mint(PURGE_CONFIRM_ACTION, &pid, "owner") }));
    assert_eq!(status_of(&r), 410, "{}", r.body);
    assert_eq!(e.store().purge(&pid).expect("read").expect("stored").state, PurgeState::Expired);
    assert!(has_evidence(&e, &ev));
}

/// T-ROLE-33: a purge asked for with the owner token says so in the confirm
/// text, and its record has `via_owner_token`.
#[test]
fn t_role_33_owner_token_purges_are_flagged() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let (pid, v) = ask_purge(&ctx, Viewer::OwnerToken, &[&ev], "");
    let text = v["confirmText"].as_str().expect("confirmText");
    assert_eq!(text, "delete 1 evidence item from the compliance store. Asked with the owner token, which an agent may hold. Reason: typed_password.");
    assert_eq!(v["viaOwnerToken"], true);
    assert!(e.store().purge(&pid).expect("read").expect("stored").via_owner_token);
    let (_, v) = ask_purge(&ctx, owner_login(), &[&ev], "");
    let text = v["confirmText"].as_str().expect("confirmText");
    assert_eq!(text, "delete 1 evidence item from the compliance store. Asked by login owner-one. Reason: typed_password.");
    assert_eq!(v["viaOwnerToken"], false);
}

/// The first [`CONFIRM_SHOWN_CHARS`] characters of a confirm text: what the
/// vault's Touch ID sheet and the phone card show.
fn shown_on_the_sheet(text: &str) -> String {
    text.chars().take(CONFIRM_SHOWN_CHARS).collect()
}

/// Steward F-1: the owner token's warning is in the first 160 characters
/// the Touch ID sheet and the phone card show, for 5 evidence ids and for
/// a collector scope, through the route and the vault's chain; the text
/// names no evidence id and is never cut.
#[test]
fn purge_confirm_text_shows_who_asked_within_160_characters() {
    let e = Env::with_run();
    let ctx = e.ctx();
    for _ in 0..2 {
        e.advance_ms(60_000);
        e.engine.run_now(RunRequest::manual("test", RunScope::All)).expect("another saved run");
    }
    let store = e.store();
    let mut ids: Vec<String> = Vec::new();
    for r in store.runs(200).expect("runs") {
        ids.extend(store.run_evidence(&r.run_id).expect("its evidence").into_iter().map(|row| row.id));
    }
    ids.sort();
    ids.dedup();
    assert!(ids.len() >= 5, "{ids:?}");
    let five: Vec<&str> = ids.iter().take(5).map(String::as_str).collect();
    let (pid, v) = ask_purge(&ctx, Viewer::OwnerToken, &five, "");
    let by_ids = v["confirmText"].as_str().expect("confirmText").to_string();
    let r = post(&ctx, ROUTE_PURGE, Viewer::OwnerToken, json!({ "collector": "agents.fixture", "reasonCode": "customer_data" }));
    assert_eq!(status_of(&r), 202, "{}", r.body);
    let by_collector = json_of(&r)["confirmText"].as_str().expect("confirmText").to_string();
    // The count is what the purge removes: the 5 named items and every item
    // that shares one of their blobs (the store's extent).
    let n = v["counts"]["evidence"].as_u64().expect("counts.evidence");
    assert!(n >= 5, "{v}");
    assert_eq!(
        by_ids,
        format!("delete {n} evidence items from the compliance store. Asked with the owner token, which an agent may hold. Reason: typed_password.")
    );
    assert!(
        by_collector.starts_with("delete ") && by_collector.ends_with(" evidence items from collector agents.fixture. Asked with the owner token, which an agent may hold. Reason: customer_data."),
        "{by_collector}"
    );
    for text in [&by_ids, &by_collector] {
        assert!(text.chars().count() <= CONFIRM_SHOWN_CHARS, "{} characters: {text}", text.chars().count());
        assert!(shown_on_the_sheet(text).contains(OWNER_TOKEN_ASKED), "{text}");
        assert_eq!(&shown_on_the_sheet(text), text, "never cut");
        for id in &ids {
            assert!(!text.contains(id.as_str()), "no evidence id on the sheet: {text}");
        }
    }
    // The sheet's own words: the same text, from the stored purge.
    let now = (e.engine.env().now)();
    assert_eq!(confirm_reason_at(&e.engine.env().store_root, now, Some(&pid)).expect("pending"), by_ids);
}

/// Steward F-1: the longest confirm text (the owner token, the largest
/// count, the longest reason code, a 64-character collector id or 200
/// 64-character ids, a long login name) stays within 160 characters, the
/// step first (a verb, for the macOS sheet) and who asked inside them.
#[test]
fn purge_confirm_text_longest_case_is_within_160_characters() {
    let rec = |via_owner_token: bool, by: String, collector: Option<String>, ids: Vec<String>, evidence: u64, reason: PurgeReason| PurgeRecord {
        purge_id: "cp_0000".into(),
        at: 0,
        by,
        via_owner_token,
        reason,
        note: Some("a note that never shows".into()),
        collector_id: collector,
        evidence_ids: ids,
        blob_sha256: Vec::new(),
        counts: cc::PurgeCounts { evidence, blobs: u64::MAX, results: u64::MAX },
        state: PurgeState::AwaitingConfirmation,
        expires_at: 0,
        done_at: None,
        run_id: None,
    };
    let long_ids: Vec<String> = (0..PURGE_MAX_IDS).map(|i| format!("ev_{i:061}")).collect();
    let mut longest = 0;
    for reason in [PurgeReason::SecretValue, PurgeReason::TypedPassword, PurgeReason::CustomerData, PurgeReason::Other] {
        for (via, by) in [(true, "owner-token".to_string()), (false, format!("login:{}", "a".repeat(200)))] {
            for (collector, ids, n) in [
                (Some("c".repeat(64)), Vec::new(), u64::MAX),
                (None, long_ids.clone(), PURGE_MAX_IDS as u64),
                (None, long_ids[..5].to_vec(), 5),
                (None, long_ids[..1].to_vec(), 1),
            ] {
                let text = purge_confirm_text(&rec(via, by.clone(), collector, ids, n, reason));
                let count = text.chars().count();
                longest = longest.max(count);
                assert!(count <= CONFIRM_SHOWN_CHARS, "{count} characters: {text}");
                let who = if via { OWNER_TOKEN_ASKED.to_string() } else { "Asked by login ".to_string() };
                assert!(text.starts_with("delete "), "the step first: {text}");
                assert!(text.contains(&who), "who asked: {text}");
                assert!(!text.contains("ev_0"), "no evidence id: {text}");
                assert!(!text.contains("note"), "{text}");
                assert!(!text.chars().any(char::is_control), "{text}");
            }
        }
    }
    assert!(longest > 120, "the longest case is really long: {longest}");
}

/// T-ROLE-34: a confirm call that sends anything but `purgeId` and
/// `confirmToken` is a 400 and deletes nothing; a correct confirm then
/// deletes only the stored scope.
#[test]
fn t_role_34_purge_confirm_scope_is_only_the_stored_purge() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let other_ev = e.evidence_of("encryption.fixture");
    let (pid, _) = ask_purge(&ctx, Viewer::OwnerToken, &[&ev], "");
    for extra in [
        json!({ "evidenceIds": [other_ev] }),
        json!({ "collector": "encryption.fixture" }),
        json!({ "reasonCode": "other" }),
        json!({ "note": "more" }),
        json!({ "label": "anything" }),
    ] {
        let mut body = json!({ "purgeId": pid, "confirmToken": mint(PURGE_CONFIRM_ACTION, &pid, "owner") });
        for (k, v) in extra.as_object().expect("object") {
            body[k] = v.clone();
        }
        let r = post(&ctx, ROUTE_PURGE, Viewer::OwnerToken, body.clone());
        assert_eq!(status_of(&r), 400, "{body}: {}", r.body);
        assert!(has_evidence(&e, &ev) && has_evidence(&e, &other_ev), "{body}: nothing deleted");
    }
    let r = post(&ctx, ROUTE_PURGE, Viewer::OwnerToken, json!({ "purgeId": pid, "confirmToken": mint(PURGE_CONFIRM_ACTION, &pid, "owner") }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    assert!(!has_evidence(&e, &ev));
    assert!(has_evidence(&e, &other_ev), "only the stored scope");
}

/// T-ROLE-35: the confirm text (the route's reply and the vault sheet) is
/// built from the stored purge only: who, how many from where, the reason
/// code; no evidence id, no client text, no note.
#[test]
fn t_role_35_purge_confirm_text_comes_from_the_stored_purge() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let r = post(&ctx, ROUTE_PURGE, owner_login(), json!({ "evidenceIds": [ev], "reasonCode": "secret_value", "label": "CLIENT-LABEL" }));
    assert_eq!(status_of(&r), 400, "a request with client text is refused: {}", r.body);
    let (pid, v) = ask_purge(&ctx, owner_login(), &[&ev], "NOTE-TEXT-in-the-request");
    let text = v["confirmText"].as_str().expect("confirmText").to_string();
    assert!(!text.contains("NOTE-TEXT"), "{text}");
    assert_eq!(text, "delete 1 evidence item from the compliance store. Asked by login owner-one. Reason: typed_password.");
    assert!(!text.contains(&ev), "no evidence id: {text}");
    let now = (e.engine.env().now)();
    assert_eq!(confirm_reason_at(&e.engine.env().store_root, now, Some(&pid)).expect("pending"), text);
    // The vault's chain reads the daemon's own store: the same words.
    let _daemon = test_engine::for_this_home();
    assert_eq!(confirm_reason(PURGE_CONFIRM_ACTION, Some(&pid)).expect("our action").expect("pending"), text);
    assert!(confirm_reason("reveal", Some(&pid)).is_none(), "other actions aren't ours");
    assert!(confirm_reason(PURGE_CONFIRM_ACTION, Some("cp_nothing")).expect("our action").is_err(), "no token for a purge that isn't pending");
}

/// T-ROLE-36: a confirmed purge's `compliance-purge` line has the purge id,
/// who, the owner-token flag, the reason code and the counts; its note is
/// in neither `auth-audit.jsonl` nor `.1`.
#[test]
fn t_role_36_purge_note_never_reaches_auth_audit() {
    let e = Env::with_run();
    let ctx = e.ctx();
    let ev = e.evidence_of("agents.fixture");
    let canary = "CANARY-7f3a91-purge-note";
    let (pid, _) = ask_purge(&ctx, owner_login(), &[&ev], canary);
    let r = post(&ctx, ROUTE_PURGE, owner_login(), json!({ "purgeId": pid, "confirmToken": mint(PURGE_CONFIRM_ACTION, &pid, "connect:owner-one") }));
    assert_eq!(status_of(&r), 200, "{}", r.body);
    let lines = purge_lines();
    let done = lines.iter().find(|(_, o)| o.starts_with("done ")).unwrap_or_else(|| panic!("no done line: {lines:?}"));
    assert_eq!(done.0, "login:owner-one");
    for part in [pid.as_str(), "viaOwnerToken=false", "reason=typed_password", "evidence=1", "blobs=1", "results="] {
        assert!(done.1.contains(part), "{part} in {}", done.1);
    }
    for path in [k2_core::auth_audit::path(), k2_core::auth_audit::rotated_path()] {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!text.contains(canary), "{} holds the note", path.display());
    }
    assert_eq!(e.store().purge(&pid).expect("read").expect("stored").note.as_deref(), Some(canary), "the note stays in compliance_purges");
}

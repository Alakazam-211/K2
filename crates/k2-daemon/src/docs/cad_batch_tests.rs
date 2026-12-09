//! `k2 doc batch` on a `.dxf` (`/cli/docs/batch`, [`super::tier0::blob_batch`])
//! through the vendored kit and the CAD pack: one version for every call,
//! K2's call cap (the kit's `MPC-E728` before any call runs), and the tool
//! route's verb gate on each call, naming the call it refuses. A temp store,
//! no daemon runtime.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::session::{AuditEvent, BlobSession, Host, Participant, Rights, SessionManager};
use k2_mpc_base::store::{DocKey, DocStore, StoreSettings};

use super::cad_read_only::{set_edit_verbs_for_test, DxfIndexOnly};
use super::caller::DocCaller;
use super::routes::{self, Call, Input, VerbError};
use super::target::{Target, Tier};
use crate::cli_response::CliResponse;

struct Editors;

impl Host for Editors {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::editor()
    }
    fn now_ms(&self) -> u64 {
        super::host::now_ms()
    }
    fn on_event(&self, _: &AuditEvent) {}
}

struct Fx {
    dir: PathBuf,
    s: Arc<BlobSession>,
    target: Target,
    _mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The sampler drawing as a `.dxf` doc, its head indexed, on K2's own kit
/// settings (its batch cap) with the edit rate out of the way.
fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("k2-cad-batch-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).expect("store"));
    let blobs = Arc::new(BlobStore::open(store.clone(), dir.join("blobs"), BlobConfig::default(), Arc::new(|| 1_000_000)).expect("blobs"));
    let mut c = super::kit_config(256 << 20, StoreSettings::DEFAULT);
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    let mgr = SessionManager::new(store, Arc::new(Editors), c).with_blob_store(blobs);
    let sampler = k2_mpc_dxf::testgen::draw_sampler(k2_mpc_dxf::testgen::Ver::R2018).build().bytes;
    let key = DocKey { space: format!("ws-cad-batch-{tag}-{n}"), path: "plan.dxf".into() };
    let s = mgr.open_blob(Arc::new(DxfIndexOnly::default()), &key, Some(&mut &sampler[..])).expect("the drawing opens");
    let target = Target { project_id: key.space.clone(), root: dir.clone(), rel: key.path.clone(), abs: dir.join(&key.path), tier: Tier::Blob };
    let f = Fx { dir, s, target, _mgr: mgr };
    f.index();
    f
}

impl Fx {
    fn index(&self) {
        if let Some(job) = self.s.index_job(None).expect("index_job") {
            job.run().expect("the head version indexed");
        }
    }

    fn version(&self) -> u64 {
        self.s.status().expect("status").version
    }

    /// `/cli/docs/batch` with `body`, as a person editing from the CLI.
    fn batch(&self, body: Value) -> Result<CliResponse, VerbError> {
        let params = HashMap::new();
        let input = Input { params: &params, body };
        let caller = DocCaller::Person { key: "sam".into(), via: "cli" };
        let c = Call { caller: &caller, on_behalf: None, target: &self.target, input: &input, rights: super::host::DocRights::FULL, turn: None };
        super::tier0::blob_batch(&self.s, &c)
    }
}

/// One call per line, as the CLI sends stdin.
fn lines(calls: &[&[&str]]) -> String {
    calls.iter().map(|c| format!("{}\n", json!({ "argv": c }))).collect()
}

fn add_line(x: u32) -> Vec<String> {
    ["entity", "add", "line", "--from", &format!("{x},0"), "--to", &format!("{x},10"), "--unit", "mm"].iter().map(|s| s.to_string()).collect()
}

fn answer(r: Result<CliResponse, VerbError>) -> Value {
    match r {
        Ok(resp) => {
            assert_eq!(resp.status, "200 OK", "{}", resp.body);
            serde_json::from_str(&resp.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", resp.body))
        }
        Err(VerbError::Response(resp)) => panic!("refused: {} {}", resp.status, resp.body),
        Err(VerbError::Session(e)) => panic!("refused by the kit: {e:?}"),
    }
}

/// A refusal either way it comes: K2's response, or the kit's session
/// error mapped as the route maps it. Returns (status, the error object).
fn refused(r: Result<CliResponse, VerbError>) -> (&'static str, Value) {
    let resp = match r {
        Ok(resp) => resp,
        Err(e) => e.into_response(),
    };
    let v: Value = serde_json::from_str(&resp.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", resp.body));
    assert_eq!(v["ok"], json!(false), "{}: {}", resp.status, resp.body);
    (resp.status, v["error"].clone())
}

/// Two adds in one batch are one version, each call's line on stdout, the
/// kit's summary naming the batch; with --json the result names each call
/// and no failed call.
#[test]
fn a_batch_of_adds_is_one_version() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("one");
    let base = f.version();
    let two: Vec<Vec<String>> = vec![add_line(1), add_line(2)];
    let stdin: String = two.iter().map(|c| format!("{}\n\n", json!({ "argv": c }))).collect();
    let v = answer(f.batch(json!({ "argv": ["batch", "--base", base.to_string()], "stdin": stdin })));
    assert_eq!(v["exit"], json!(0), "{v}");
    assert_eq!(f.version(), base + 1, "one version for both calls: {v}");
    assert_eq!(v["version"], json!(base + 1), "{v}");
    let out = v["stdout"].as_str().unwrap_or_else(|| panic!("stdout: {v}"));
    // Each call's line, then the batch's one line: the two new handles and
    // the version (`@h:A @h:B · vN`).
    let rows: Vec<&str> = out.lines().collect();
    assert_eq!(rows.len(), 3, "a line per call and the batch's one line: {out:?}");
    let made: Vec<&str> = rows[2].split(' ').collect();
    assert_eq!(made.len(), 4, "two handles, the dot, the version: {:?}", rows[2]);
    assert!(made[0].starts_with("@h:") && made[1].starts_with("@h:") && made[0] != made[1], "{:?}", rows[2]);
    assert_eq!((made[2], made[3]), ("·", format!("v{}", base + 1).as_str()), "{:?}", rows[2]);
    for h in &made[..2] {
        assert!(rows[..2].iter().any(|r| r.contains(h)), "a call line names {h}: {out:?}");
    }
    assert!(v["stderr"].as_str().is_some_and(|e| e.contains("batch")), "the kit's summary names the batch: {v}");

    f.index();
    let base = f.version();
    let v = answer(f.batch(json!({ "argv": ["batch", "--base", base.to_string()], "stdin": lines(&[&["entity", "add", "line", "--from", "5,0", "--to", "5,9", "--unit", "mm"]]), "json": true })));
    let r = &v["result"];
    assert!(!v["stdout"].as_str().is_some_and(|o| o.contains(" · v")), "no text line with --json: {v}");
    assert_eq!(r["batch"]["calls"].as_array().map(Vec::len), Some(1), "{r}");
    assert_eq!(r["batch"]["failed_at"], Value::Null, "{r}");
    assert_eq!(r["version"]["after"], json!(base + 1), "{r}");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// More calls than K2's cap: the kit's MPC-E728 (exit 2), before any call
/// runs; nothing recorded.
#[test]
fn a_batch_over_k2s_cap_is_refused_before_any_call_runs() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("cap");
    let base = f.version();
    let n = super::BATCH_MAX_CALLS as u32 + 1;
    let stdin: String = (0..n).map(|x| format!("{}\n", json!({ "argv": add_line(x) }))).collect();
    let (status, e) = refused(f.batch(json!({ "argv": ["batch", "--base", base.to_string()], "stdin": stdin })));
    assert_eq!((e["id"].as_str(), e["exit"].as_u64(), e["failedAt"].clone()), (Some("MPC-E728"), Some(2), Value::Null), "{status} {e}");
    assert!(status.starts_with("400"), "{status} {e}");
    assert_eq!(f.version(), base, "nothing recorded");
    // Counted before any line is read: 101 lines whose last isn't a call
    // still meet the cap, not the bad line.
    let mut bad: String = (0..n - 1).map(|x| format!("{}\n", json!({ "argv": add_line(x) }))).collect();
    bad.push_str("not a call\n");
    let (status, e) = refused(f.batch(json!({ "argv": ["batch", "--base", base.to_string()], "stdin": bad })));
    assert_eq!((status, e["id"].as_str()), ("400 Bad Request", Some("MPC-E728")), "{e}");
    // At the cap it runs.
    let stdin: String = (0..n - 1).map(|x| format!("{}\n", json!({ "argv": add_line(x) }))).collect();
    let v = answer(f.batch(json!({ "argv": ["batch", "--base", base.to_string()], "stdin": stdin })));
    assert_eq!((v["exit"].as_u64(), f.version()), (Some(0), base + 1), "{v}");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// Each call meets the tool route's gate first: a verb the drawing doesn't
/// have, or an edit while the drawing's edit verbs are off, refuses the
/// batch with the call's number (error.failedAt) and nothing run. Stdin that
/// isn't one call per line is refused by its line.
#[test]
fn each_call_meets_the_verb_gate_and_a_refusal_names_it() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("gate");
    let base = f.version();
    let argv = json!(["batch", "--base", base.to_string()]);

    let (status, e) = refused(f.batch(json!({ "argv": argv, "stdin": lines(&[&["entity", "add", "line"], &["paint", "it"]]) })));
    assert!(status.starts_with("400"), "{status} {e}");
    assert_eq!((e["code"].as_str(), e["failedAt"].as_u64()), (Some("not_a_text_doc"), Some(2)), "{e}");
    assert!(e["hint"].as_str().is_some_and(|h| h.starts_with("batch call 2: ")), "{e}");

    for (stdin, line) in [("{\"argv\":[\"entity\",\"add\"]}\nnot json\n", "line 2"), ("\n{\"argv\":[]}\n", "line 2"), ("{\"argv\":[1]}\n", "line 1")] {
        let (status, e) = refused(f.batch(json!({ "argv": argv, "stdin": stdin })));
        assert!(status.starts_with("400"), "{status} {e}");
        assert!(e["hint"].as_str().is_some_and(|h| h.contains(line)), "{stdin:?}: {e}");
    }
    let (status, e) = refused(f.batch(json!({ "argv": argv, "stdin": "\n \n" })));
    assert!(status.starts_with("400") && e["hint"].as_str().is_some_and(|h| h.contains("no calls")), "{status} {e}");
    let (status, e) = refused(f.batch(json!({ "argv": argv })));
    assert!(status.starts_with("400") && e["hint"].as_str().is_some_and(|h| h.contains("stdin")), "{status} {e}");

    // The CAD core on with the edit verbs off: the drawing's writer refuses
    // the edit call by its number, as the tool route refuses it.
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(false));
    let (status, e) = refused(f.batch(json!({ "argv": argv, "stdin": lines(&[&["entity", "add", "line", "--from", "0,0", "--to", "1,1", "--unit", "mm"]]) })));
    assert!(status.starts_with("409"), "{status} {e}");
    assert_eq!((e["code"].as_str(), e["failedAt"].as_u64(), e["exit"].as_u64()), (Some(super::cad_read_only::CODE), Some(1), Some(3)), "{e}");
    assert_eq!(f.version(), base, "nothing ran");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// The route is POST-only behind the guard.
#[test]
fn the_batch_route_is_post_only() {
    assert!(routes::ROUTES.contains(&routes::BATCH));
    let params = HashMap::new();
    let resp = routes::handle("GET", routes::BATCH, &params, b"", &super::caller::owner());
    assert!(resp.status.starts_with("405"), "GET {}: {}", routes::BATCH, resp.status);
}

/// A drawing's edit in text ends with its one line, `@h:H · vN`: the entity
/// it changed and the version it made. A dry run, a read and a refusal make
/// no version and have none.
#[test]
fn an_edit_in_text_names_its_entity_and_version() {
    use k2_mpc_base::session::{ParticipantKind, Stay};
    use k2_mpc_base::tools::ToolOptions;
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("line");
    let conn = f.s.join(Participant::new("person:sam", "Sam", "#123456", ParticipantKind::Person, "cli"), Stay::Held).expect("join").conn;
    let sampler = k2_mpc_dxf::testgen::draw_sampler(k2_mpc_dxf::testgen::Ver::R2018).build().bytes;
    let d = k2_mpc_dxf::verbs::run(&sampler, "draw page", &["--version", "1", "--space", "model"]).expect("a page");
    let page: Value = serde_json::from_str(&d.data.to_json()).expect("json");
    let h = page["entities"]
        .as_array()
        .and_then(|es| es.iter().find(|e| e["kind"] == "LINE"))
        .and_then(|e| e["h"].as_str())
        .expect("a LINE on the sampler's model page")
        .to_string();
    let h = if h.starts_with("@h:") { h } else { format!("@h:{h}") };
    let base = f.version();
    let mv = |extra: &[&str]| -> Vec<String> {
        let mut a: Vec<String> = ["entity", "move", h.as_str(), "--by", "10,0", "--unit", "mm", "--base"].iter().map(|s| s.to_string()).collect();
        a.push(base.to_string());
        a.extend(extra.iter().map(|s| s.to_string()));
        a
    };
    let text = ToolOptions::new();
    let dry = f.s.run_tool(conn, &mv(&["--dry-run"]), &text).expect("the dry run");
    assert_eq!((dry.exit, super::tier0::made_line(&dry)), (0, None), "a dry run makes no version");
    let read = f.s.run_tool(conn, &["entity".to_string(), "list".to_string()], &text).expect("a read");
    assert_eq!(super::tier0::made_line(&read), None, "a read makes no version");
    let real = f.s.run_tool(conn, &mv(&[]), &text).expect("the move");
    assert_eq!(real.exit, 0, "{}", String::from_utf8_lossy(&real.stdout));
    assert_eq!(super::tier0::made_line(&real), Some(format!("{h} · v{}", base + 1)), "the entity moved and the version made");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// A Call on the fixture's drawing, for `caller` (acting for `on_behalf`)
/// with `rights` and `body`.
fn with_call<R>(f: &Fx, caller: &DocCaller, on_behalf: Option<&str>, rights: super::host::DocRights, body: Value, run: impl FnOnce(&Call) -> R) -> R {
    let params = HashMap::new();
    let input = Input { params: &params, body };
    let c = Call { caller, on_behalf, target: &f.target, input: &input, rights, turn: None };
    run(&c)
}

fn read_only() -> super::host::DocRights {
    super::host::DocRights { edit: false, ..super::host::DocRights::FULL }
}

fn words(w: &[&str]) -> Vec<String> {
    w.iter().map(|s| s.to_string()).collect()
}

/// `k2 doc origin ...` through the tool route's origin handler, as `caller`.
fn origin(f: &Fx, caller: &DocCaller, on_behalf: Option<&str>, w: &[&str]) -> Value {
    with_call(f, caller, on_behalf, super::host::DocRights::FULL, json!({ "argv": w }), |c| answer(super::tier0::origin_route(&f.s, c)))
}

/// What K2 adds to `calls` for `caller`'s session (the note when it did).
fn added(f: &Fx, caller: &DocCaller, on_behalf: Option<&str>, calls: &mut [Vec<String>]) -> Option<String> {
    with_call(f, caller, on_behalf, super::host::DocRights::FULL, json!({}), |c| {
        let j = super::tier0::join(&f.s, c, k2_mpc_base::session::Stay::UntilIdle).expect("join");
        super::tier0::with_origin(c, calls, j.conn)
    })
}

/// `k2 doc origin set X,Y` keeps the session's origin on the drawing, and K2
/// adds `--origin X,Y` to each of that session's geometry calls that gives
/// none (never a read, never a call with its own), with a note; show and
/// clear answer as tool calls; a bad point is usage; with the edit verbs off
/// nothing is added.
#[test]
fn a_session_origin_goes_on_each_geometry_call_and_says_so() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("origin");
    let sam = DocCaller::Person { key: "sam".into(), via: "cli" };
    let v = origin(&f, &sam, None, &["origin", "set", "100,50"]);
    assert_eq!((v["exit"].as_u64(), v["origin"].as_str()), (Some(0), Some("100,50")), "{v}");
    assert!(v["stdout"].as_str().is_some_and(|o| o.starts_with("origin 100,50 on plan.dxf")), "{v}");
    let mut calls = vec![
        add_line(0),
        words(&["entity", "find", "--layer", "0"]),
        words(&["entity", "move", "@h:1", "--by", "1,0", "--origin", "0,0"]),
        words(&["entity", "delete", "--window", "0,0,9,9", "--count", "2"]),
    ];
    let before = calls.clone();
    let note = added(&f, &sam, None, &mut calls).expect("a note when one was added");
    assert_eq!(&calls[0][calls[0].len() - 2..], &words(&["--origin", "100,50"])[..], "{:?}", calls[0]);
    assert_eq!((&calls[1], &calls[2]), (&before[1], &before[2]), "a read and a call with its own keep theirs");
    assert_eq!(&calls[3][calls[3].len() - 2..], &words(&["--origin", "100,50"])[..], "a delete by window: {:?}", calls[3]);
    assert!(note.contains("--origin 100,50") && note.contains("origin clear plan.dxf"), "{note}");
    assert_eq!(origin(&f, &sam, None, &["origin"])["origin"], json!("100,50"));

    for bad in [&["origin", "set", "x,1"][..], &["origin", "set"], &["origin", "move", "1,1"], &["origin", "set", "1,2", "3"]] {
        let r = with_call(&f, &sam, None, super::host::DocRights::FULL, json!({ "argv": bad }), |c| {
            super::tier0::origin_route(&f.s, c).unwrap_or_else(|e| e.into_response())
        });
        assert!(r.status.starts_with("400"), "{bad:?}: {} {}", r.status, r.body);
    }

    set_edit_verbs_for_test(Some(false));
    let mut off = vec![add_line(0)];
    assert_eq!(added(&f, &sam, None, &mut off), None, "the edit verbs off: nothing added");
    set_edit_verbs_for_test(Some(true));

    let v = origin(&f, &sam, None, &["origin", "clear"]);
    assert_eq!(v["origin"], Value::Null, "{v}");
    let mut after = vec![add_line(0)];
    assert_eq!(added(&f, &sam, None, &mut after), None, "cleared");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// Two sessions of one workspace on one drawing (two passport sessions, as
/// two tabs or a subagent), and the same session acting for a person: each
/// keeps its own origin. One leaving ends its own only; the other's goes on
/// with its next call. The kit's idle end of the connection ends them.
#[test]
fn each_session_keeps_its_own_origin_and_one_leaving_keeps_the_others() {
    use k2_mpc_base::session::{AuditEvent, Host, LeaveReason, Stay};
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("sessions");
    let ws = f.target.project_id.clone();
    let one = DocCaller::Agent { project_id: ws.clone(), session: Some("tab-one".into()) };
    let two = DocCaller::Agent { project_id: ws.clone(), session: Some("tab-two".into()) };
    origin(&f, &one, None, &["origin", "set", "1,1"]);
    origin(&f, &two, None, &["origin", "set", "2,2"]);
    assert_eq!(origin(&f, &one, Some("person:owner"), &["origin"])["origin"], Value::Null, "acting for a person: another session");
    let mut a = vec![add_line(0)];
    let mut b = vec![add_line(0)];
    added(&f, &one, None, &mut a).expect("one's");
    added(&f, &two, None, &mut b).expect("two's");
    assert_eq!(&a[0][a[0].len() - 1], "1,1");
    assert_eq!(&b[0][b[0].len() - 1], "2,2");

    // Session one leaves (the leave route's two steps): its origin goes,
    // two's stays and binds to two's next connection.
    with_call(&f, &one, None, super::host::DocRights::FULL, json!({}), |c| {
        let j = super::tier0::join(&f.s, c, Stay::UntilIdle).expect("join");
        f.s.leave(j.conn).expect("leave");
        super::cad_origin::left(&super::cad_origin::session_of(c), &f.target.key(), j.conn);
    });
    assert_eq!(origin(&f, &one, None, &["origin"])["origin"], Value::Null, "one left: its origin went");
    let mut b = vec![add_line(0)];
    added(&f, &two, None, &mut b).expect("two's stays after one left");
    assert_eq!(&b[0][b[0].len() - 1], "2,2");

    // The kit ends two's connection on its idle time: two's goes with it.
    let conn = with_call(&f, &two, None, super::host::DocRights::FULL, json!({}), |c| {
        super::tier0::join(&f.s, c, Stay::UntilIdle).expect("join").conn
    });
    super::host::K2Host::default().on_event(&AuditEvent::Left {
        key: f.target.key(),
        pid: format!("agent:{ws}"),
        conn,
        reason: LeaveReason::Idle,
    });
    assert_eq!(origin(&f, &two, None, &["origin"])["origin"], Value::Null, "the kit's idle end ended two's");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// Setting or clearing an origin, and a batch, need edit; showing needs read.
#[test]
fn an_origin_and_a_batch_need_edit() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("rights");
    let reader = DocCaller::Person { key: "rita".into(), via: "cli" };
    for w in [&["origin", "set", "1,2"][..], &["origin", "clear"]] {
        let r = with_call(&f, &reader, None, read_only(), json!({ "argv": w }), |c| {
            super::tier0::origin_route(&f.s, c).unwrap_or_else(|e| e.into_response())
        });
        assert!(r.status.starts_with("403"), "{w:?}: {} {}", r.status, r.body);
        assert!(r.body.contains("doc_forbidden"), "{}", r.body);
    }
    let v = with_call(&f, &reader, None, read_only(), json!({ "argv": ["origin"] }), |c| answer(super::tier0::origin_route(&f.s, c)));
    assert_eq!(v["origin"], Value::Null, "a reader may look: {v}");
    let base = f.version();
    let (status, e) = refused(with_call(&f, &reader, None, read_only(), json!({ "argv": ["batch"], "stdin": lines(&[&["entity", "add", "line"]]) }), |c| {
        super::tier0::blob_batch(&f.s, c)
    }));
    assert!(status.starts_with("403"), "{status} {e}");
    assert_eq!((e["code"].as_str(), e["failedAt"].clone()), (Some("doc_forbidden"), Value::Null), "{e}");
    assert_eq!(f.version(), base, "nothing ran");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// The kit refuses call 2 after call 1 planned: one shape (4xx, the pack's
/// id, failedAt 2), no version, the drawing's bytes as they were.
#[test]
fn a_call_the_kit_refuses_after_another_planned_changes_nothing() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("call2");
    let base = f.version();
    let bytes = |f: &Fx| -> Vec<u8> {
        let caller = DocCaller::Person { key: "sam".into(), via: "cli" };
        with_call(f, &caller, None, super::host::DocRights::FULL, json!({}), |c| {
            let j = super::tier0::join(&f.s, c, k2_mpc_base::session::Stay::UntilIdle).expect("join");
            let r = f.s.read(j.conn).expect("read");
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut { r.reader }, &mut b).expect("bytes");
            b
        })
    };
    let before = bytes(&f);
    let stdin = format!("{}\n{}\n", json!({ "argv": add_line(3) }), json!({ "argv": ["entity", "move", "@h:FFFFF0", "--by", "1,0", "--unit", "mm"] }));
    for json_mode in [false, true] {
        let (status, e) = refused(f.batch(json!({ "argv": ["batch", "--base", base.to_string()], "stdin": stdin, "json": json_mode })));
        assert!(status.starts_with('4'), "{status} {e}");
        assert_eq!(e["failedAt"], json!(2), "json {json_mode}: {e}");
        assert!(e["hint"].as_str().is_some_and(|h| h.starts_with("batch call 2: ")), "{e}");
        assert!(e["id"].as_str().is_some_and(|id| id.starts_with("DXF-E") || id.starts_with("CAD-E")), "the pack's refusal: {e}");
        assert_eq!(f.version(), base, "no version");
    }
    assert_eq!(bytes(&f), before, "the drawing as it was");
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// While the session keeps an origin, `entity find --window` (which takes no
/// --origin) is refused with a hint, so it never picks another area than
/// `entity delete --window` does; without one it runs.
#[test]
fn a_find_by_area_under_an_origin_is_refused() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let f = fx("find");
    let sam = DocCaller::Person { key: "sam".into(), via: "cli" };
    let find = json!({ "argv": ["entity", "find", "--window", "-1000,-1000,1000,1000"] });
    let ran = with_call(&f, &sam, None, super::host::DocRights::FULL, find.clone(), |c| answer(super::tier0::blob_tool(&f.s, c)));
    assert_eq!(ran["exit"], json!(0), "no origin: the find runs: {ran}");
    origin(&f, &sam, None, &["origin", "set", "10,20"]);
    let (status, e) = refused(with_call(&f, &sam, None, super::host::DocRights::FULL, find, |c| super::tier0::blob_tool(&f.s, c)));
    assert!(status.starts_with("400"), "{status} {e}");
    assert!(e["hint"].as_str().is_some_and(|h| h.contains("origin 10,20") && h.contains("--dry-run")), "{e}");
    origin(&f, &sam, None, &["origin", "clear"]);
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

/// The drawing's bytes now.
fn bytes_of(f: &Fx) -> Vec<u8> {
    let caller = DocCaller::Person { key: "sam".into(), via: "cli" };
    with_call(f, &caller, None, super::host::DocRights::FULL, json!({}), |c| {
        let j = super::tier0::join(&f.s, c, k2_mpc_base::session::Stay::UntilIdle).expect("join");
        let r = f.s.read(j.conn).expect("read");
        let mut b = Vec::new();
        std::io::Read::read_to_end(&mut { r.reader }, &mut b).expect("bytes");
        b
    })
}

/// A tool call (`k2 doc <argv> <f>`) as `caller`, at the head (`--base`),
/// in text; asks for exit 0.
fn edit(f: &Fx, caller: &DocCaller, argv: &[&str]) -> Value {
    let mut a = words(argv);
    a.extend(["--base".to_string(), f.version().to_string()]);
    let v = with_call(f, caller, None, super::host::DocRights::FULL, json!({ "argv": a }), |c| answer(super::tier0::blob_tool(&f.s, c)));
    assert_eq!(v["exit"], json!(0), "{argv:?}: {v}");
    f.index();
    v
}

/// On the vendored CAD v0.6.0, end to end through the tool route: a
/// session's origin shifts a geometry call's points (the same bytes as the
/// points shifted by hand, no --unit needed), and a delete by window picks
/// the shifted area; `--mine` keeps a delete to the caller's own entities.
#[test]
fn on_cad_0_6_an_origin_shifts_points_and_mine_keeps_to_the_callers_own() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);
    set_edit_verbs_for_test(Some(true));
    let (a, b) = (fx("e2e-origin"), fx("e2e-by-hand"));
    let sam = DocCaller::Person { key: "sam".into(), via: "cli" };
    let ada = DocCaller::Person { key: "ada".into(), via: "cli" };
    origin(&a, &sam, None, &["origin", "set", "100000,100000"]);
    let v = edit(&a, &sam, &["entity", "add", "line", "--from", "0,0", "--to", "10,0"]);
    assert!(v["notes"].as_str().is_some_and(|n| n.contains("--origin 100000,100000 added")), "the note: {v}");
    assert!(v["stdout"].as_str().is_some_and(|o| o.lines().last().is_some_and(|l| l.starts_with("@h:") && l.contains(" · v"))), "{v}");
    edit(&b, &sam, &["entity", "add", "line", "--from", "100000,100000", "--to", "100010,100000"]);
    assert_eq!(bytes_of(&a), bytes_of(&b), "an origin's call is the call with its points shifted by hand");

    // The delete's window is shifted too: it finds the line there.
    edit(&a, &sam, &["entity", "delete", "--window", "-1,-1,11,1", "--count", "1", "--dry-run"]);
    // Ada (no origin) adds a line in the same area; both are counted there.
    edit(&a, &ada, &["entity", "add", "line", "--from", "100000,100002", "--to", "100010,100002"]);
    edit(&a, &sam, &["entity", "delete", "--window", "-1,-1,11,3", "--count", "2", "--dry-run"]);
    // Sam's --mine deletes Sam's line only.
    let before = a.version();
    edit(&a, &sam, &["entity", "delete", "--window", "-1,-1,11,3", "--mine", "--count", "1"]);
    assert_eq!(a.version(), before + 1, "one version");
    edit(&a, &ada, &["entity", "delete", "--window", "99999,99999,100011,100003", "--count", "1", "--dry-run"]);
    edit(&a, &ada, &["entity", "delete", "--window", "99999,99999,100011,100003", "--mine", "--count", "1", "--dry-run"]);
    set_edit_verbs_for_test(None);
    super::cores::tests::all_off();
}

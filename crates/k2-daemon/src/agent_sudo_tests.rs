//! Agent sudo on the real route code, with a fake root helper: a bite per
//! guard (the fence at each request, the cwd rule, installs with no card,
//! the `sudo.run` wall, the switch's pass-through, POST-only, the audit).

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use k2_root_proto::login::{LoginVerb, OnOff, Status as LoginStatus};
use k2_root_proto::rootexec::{self, Approval, Captured, RunRequest, RunResult};
use serde_json::{json, Value};

use super::*;
use crate::compute_routes::Who;
use crate::permission::actions::held::tests::{seed, Ws};

// ── the fake helper (the card and server-login tests use it too) ────

pub(crate) struct FakeHost {
    pub exec_ok: bool,
    pub login_ok: bool,
    pub status: Mutex<LoginStatus>,
    pub runs: Mutex<Vec<RunRequest>>,
    pub stops: Mutex<Vec<String>>,
    /// Each `login` verb, with its stdin as text.
    pub logins: Mutex<Vec<(LoginVerb, Option<String>)>>,
    /// What `login nopasswd off` names as still granting it.
    pub still: Mutex<Vec<String>>,
    /// While true, `exec_run` waits (a long install) until `exec_stop` or
    /// [`FakeHost::release`].
    pub hold: Mutex<bool>,
    pub hold_cv: Condvar,
}

impl FakeHost {
    pub(crate) fn new() -> FakeHost {
        FakeHost {
            exec_ok: true,
            login_ok: true,
            status: Mutex::new(LoginStatus { user: "ubuntu".into(), ..LoginStatus::default() }),
            runs: Mutex::new(Vec::new()),
            stops: Mutex::new(Vec::new()),
            logins: Mutex::new(Vec::new()),
            still: Mutex::new(Vec::new()),
            hold: Mutex::new(false),
            hold_cv: Condvar::new(),
        }
    }
    pub(crate) fn holding() -> FakeHost {
        FakeHost { hold: Mutex::new(true), ..FakeHost::new() }
    }
    pub(crate) fn release(&self) {
        *self.hold.lock().unwrap() = false;
        self.hold_cv.notify_all();
    }
    pub(crate) fn stopped(&self, id: &str) -> bool {
        self.stops.lock().unwrap().iter().any(|s| s == id)
    }
    pub(crate) fn runs(&self) -> Vec<RunRequest> {
        self.runs.lock().unwrap().clone()
    }
    pub(crate) fn changes(&self) -> Vec<(LoginVerb, Option<String>)> {
        self.logins.lock().unwrap().iter().filter(|(v, _)| *v != LoginVerb::Status).cloned().collect()
    }
}

impl Host for FakeHost {
    fn gate(&self, ns: &'static str) -> Result<(), String> {
        match ns {
            "exec" if self.exec_ok => Ok(()),
            "login" if self.login_ok => Ok(()),
            _ => Err(format!("no {ns} helper in this test")),
        }
    }
    fn exec_run(&self, req: &RunRequest) -> Result<RunResult, String> {
        self.runs.lock().unwrap().push(req.clone());
        let mut held = self.hold.lock().unwrap();
        while *held {
            held = self.hold_cv.wait(held).unwrap();
        }
        drop(held);
        let stopped = self.stopped(&req.id);
        Ok(RunResult {
            ok: true,
            id: req.id.clone(),
            exit: if stopped { None } else { Some(0) },
            timed_out: false,
            stopped,
            stdout: Captured { head: "ran it\n".into(), ..Captured::default() },
            stderr: Captured::default(),
            millis: 5,
        })
    }
    fn exec_stop(&self, id: &str) -> Result<(), String> {
        self.stops.lock().unwrap().push(id.to_string());
        self.release();
        Ok(())
    }
    fn login(&self, verb: LoginVerb, stdin: Option<&[u8]>) -> Result<String, String> {
        self.logins.lock().unwrap().push((verb, stdin.map(|b| String::from_utf8_lossy(b).into_owned())));
        let mut st = self.status.lock().unwrap();
        match verb {
            LoginVerb::SetPassword => st.password_set = true,
            LoginVerb::SudoRule(w) => st.sudo_rule = w == OnOff::On,
            LoginVerb::Nopasswd(w) => {
                st.nopasswd = w == OnOff::On;
                if w == OnOff::Off {
                    return Ok(json!({ "ok": true, "still_granted_by": *self.still.lock().unwrap() }).to_string());
                }
            }
            LoginVerb::Status => return Ok(serde_json::to_string(&*st).expect("status json")),
        }
        Ok("{\"ok\":true}".into())
    }
}

/// This thread's helper for the test; the real one again on drop.
pub(crate) struct HostGuard;

impl Drop for HostGuard {
    fn drop(&mut self) {
        set_host_for_test(None);
    }
}

pub(crate) fn use_host(h: FakeHost) -> (Arc<FakeHost>, HostGuard) {
    let h = Arc::new(h);
    set_host_for_test(Some(h.clone()));
    (h, HostGuard)
}

pub(crate) struct Env {
    _home: crate::test_support::TempHome,
}

pub(crate) fn env() -> Env {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    Env { _home: home }
}

pub(crate) fn set_fence(ws: &Ws, mode: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET isolation_mode = ?2 WHERE id = ?1", rusqlite::params![ws.id, mode]).expect("fence");
}

fn set_path(ws: &Ws, path: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET path = ?2 WHERE id = ?1", rusqlite::params![ws.id, path]).expect("path");
}

pub(crate) fn agent(ws: &Ws) -> Who {
    Who::Agent { project_id: ws.id.clone(), session_id: format!("sess-{}", &ws.id[..8]) }
}

fn post(who: &Who, path: &str, body: Value) -> (u16, Value) {
    let r = handle(path, who, true, body.to_string().as_bytes(), &HashMap::new(), "cell");
    let code: u16 = r.status[..3].parse().expect("status");
    (code, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn sudo(who: &Who, args: &[&str]) -> (u16, Value) {
    post(who, RUN, json!({ "args": args, "cwd": "/" }))
}

/// This test's `agent-sudo` rows.
pub(crate) fn rows(event: &str) -> Vec<Value> {
    k2_core::auth_audit::tail(k2_core::auth_audit::MAX_TAIL)
        .expect("audit")
        .into_iter()
        .filter(|r| r["event"] == json!(event))
        .collect()
}

fn ask_line(ws: &Ws, body: &Value, resp: &Value) -> Value {
    let params = HashMap::new();
    crate::permission::walls::permission_for(&crate::permission::walls::Refused {
        status: 403,
        method: "POST",
        path: RUN,
        params: &params,
        body: Some(body),
        response: resp,
        workspace_id: &ws.id,
    })
    .expect("a 403 always has a permission object")
}

const INSTALL: &[&str] = &["apt-get", "install", "-y", "jq"];

// ── the fence ───────────────────────────────────────────────────────

#[test]
fn a_fenced_agent_has_no_root_even_with_the_switch_on_and_even_for_installs() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    h.status.lock().unwrap().nopasswd = true;
    let ws = seed("sf");
    set_fence(&ws, "fence");
    for args in [INSTALL, &["systemctl", "restart", "nginx"][..]] {
        let (s, v) = sudo(&agent(&ws), args);
        assert_eq!((s, &v["code"], &v["message"]), (403, &json!(NO_ROOT_FENCED), &json!(FENCED_MESSAGE)), "{v}");
        // The message is the rule: no Ask-with line, and no "It can't be
        // requested." either (no `requestable:false`).
        let p = ask_line(&ws, &json!({ "args": args }), &v);
        assert_eq!(p, json!({ "rule": true, "where": crate::permission::walls::SUDO_FENCED_WHERE }), "{p}");
    }
    assert!(h.runs().is_empty(), "nothing ran");
    assert!(!may_install(&ws.id));
    // Any mode but `off` is fenced.
    set_fence(&ws, "jail");
    assert_eq!(sudo(&agent(&ws), INSTALL).1["code"], json!(NO_ROOT_FENCED));
}

#[test]
fn a_fence_flip_takes_effect_at_the_next_request() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sg");
    assert_eq!(sudo(&agent(&ws), INSTALL).0, 200);
    assert_eq!(h.runs().len(), 1);
    set_fence(&ws, "fence");
    assert_eq!(sudo(&agent(&ws), INSTALL).1["code"], json!(NO_ROOT_FENCED));
    assert_eq!(h.runs().len(), 1, "the fenced request ran nothing");
    set_fence(&ws, "off");
    assert_eq!(sudo(&agent(&ws), INSTALL).0, 200);
    assert_eq!(h.runs().len(), 2);
}

#[test]
fn a_fenced_shell_tab_has_no_root_either() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sh");
    let shell = Who::Shell { project_id: ws.id.clone(), session_id: "sess-shell".into() };
    let (s, v) = sudo(&shell, &["ls", "/root"]);
    assert_eq!((s, &v["status"]), (200, &json!("passthrough")), "a person's tab: the real sudo; {v}");
    set_fence(&ws, "fence");
    assert_eq!(sudo(&shell, &["ls", "/root"]).1["code"], json!(NO_ROOT_FENCED));
    assert!(h.runs().is_empty());
}

// ── the cwd rule ────────────────────────────────────────────────────

#[test]
fn a_cwd_inside_a_fenced_workspace_is_refused_for_an_unfenced_caller() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let (me, fenced) = (seed("sc"), seed("sd"));
    let dir = std::env::temp_dir().join(format!("k2-sudo-cwd-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("sub")).expect("dir");
    set_path(&fenced, dir.to_str().unwrap());
    set_fence(&fenced, "fence");
    // A link from outside into the fenced folder resolves to it.
    let link = std::env::temp_dir().join(format!("k2-sudo-link-{}", uuid::Uuid::new_v4().simple()));
    k2_core::test_env::symlink(dir.join("sub"), &link).expect("link");
    for cwd in [dir.join("sub"), dir.join("not-there/yet"), link.clone()] {
        let (s, v) = post(&agent(&me), RUN, json!({ "args": INSTALL, "cwd": cwd }));
        assert_eq!((s, &v["code"]), (403, &json!(CWD_IN_FENCED)), "{}: {v}", cwd.display());
        let m = v["message"].as_str().unwrap();
        assert!(!m.contains("terminal") && !m.contains("type sudo"), "{m}");
    }
    // A `..` in the folder is refused before anything else.
    let (s, v) = post(&agent(&me), RUN, json!({ "args": INSTALL, "cwd": dir.join("sub/../sub") }));
    assert_eq!((s, &v["code"]), (400, &json!("usage")), "{v}");
    // `-D` names the folder too.
    let (_, v) = post(&agent(&me), RUN, json!({ "args": ["-D", dir.join("sub"), "apt-get", "install", "-y", "jq"], "cwd": "/" }));
    assert_eq!(v["code"], json!(CWD_IN_FENCED), "{v}");
    assert!(h.runs().is_empty(), "nothing ran");
    // Off the fence: the same folder is fine.
    set_fence(&fenced, "off");
    let (s, v) = post(&agent(&me), RUN, json!({ "args": INSTALL, "cwd": dir.join("sub") }));
    assert_eq!(s, 200, "{v}");
    std::fs::remove_file(&link).expect("cleanup link");
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

// ── installs, cards, the switch ─────────────────────────────────────

#[test]
fn an_install_runs_with_no_card_and_approval_install() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("si");
    let (s, v) = post(&agent(&ws), RUN, json!({ "args": INSTALL, "cwd": "/", "stdin": "a secret-ish piped text" }));
    assert_eq!((s, &v["status"], &v["approval"], &v["kind"]), (200, &json!("done"), &json!("install"), &json!("packages")), "{v}");
    assert_eq!(v["exit"], json!(0));
    let runs = h.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].argv, INSTALL.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!((runs[0].approval, runs[0].approval_ref.as_str(), runs[0].workspace.as_str()), (Approval::Install, "", ws.id.as_str()));
    assert!(runs[0].check().is_ok(), "the helper would take it: {:?}", runs[0].check());
    // One audit row with the exact argv line, never stdin or output.
    let done: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["outcome"] == json!("done")).collect();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0]["detail"]["argv"], json!("apt-get install -y jq"));
    assert_eq!(done[0]["detail"]["kind"], json!("packages"));
    let raw = serde_json::to_string(&rows(AUDIT_EVENT)).unwrap();
    assert!(!raw.contains("secret-ish") && !raw.contains("ran it"), "{raw}");
}

#[test]
fn any_other_command_is_the_sudo_run_wall_with_the_exact_argv() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("so");
    let args = ["tee", "/etc/nginx/conf.d/a b.conf", "it's"];
    let body = json!({ "args": args, "cwd": "/srv" });
    let (s, v) = post(&agent(&ws), RUN, body.clone());
    assert_eq!((s, &v["code"]), (403, &json!(NEEDS_PERSON)), "{v}");
    let line = v["argv"].as_str().expect("argv");
    assert_eq!(rootexec::parse_argv_line(line), Some(args.iter().map(|s| s.to_string()).collect()), "{line}");
    assert_eq!(v["cwd"], json!("/srv"));
    let p = ask_line(&ws, &body, &v);
    assert_eq!(p["action"], json!("sudo.run"), "{p}");
    assert_eq!(p["params"]["argv"], json!(line), "{p}");
    // The printed line: `argv=` is one shell word that a shell reads back
    // as the argv line, which decodes to the exact argv.
    let cmd = p["command"].as_str().expect("command");
    let word = cmd
        .split_once("permission request sudo.run argv=")
        .and_then(|(_, rest)| rest.rsplit_once(" cwd=/srv --why \""))
        .map(|(w, _)| w)
        .unwrap_or_else(|| panic!("not the sudo.run line: {cmd}"));
    assert_eq!(rootexec::parse_argv_line(word), Some(vec![line.to_string()]), "{word}");
    assert!(h.runs().is_empty(), "a refusal runs nothing");
    // `-n` (never wait): the same refusal.
    assert_eq!(sudo(&agent(&ws), &["-n", "systemctl", "restart", "nginx"]).1["code"], json!(NEEDS_PERSON));
    // VAR=value words ride as `env VAR=value …`.
    let (_, v) = sudo(&agent(&ws), &["FOO=bar", "systemctl", "restart", "nginx"]);
    assert_eq!(v["argv"], json!("env FOO=bar systemctl restart nginx"), "{v}");
    let refused: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["detail"]["code"] == json!(NEEDS_PERSON)).collect();
    assert_eq!(refused.len(), 3, "each ask is a row: {refused:?}");
}

/// The teaching text: the card, never a terminal, never "type sudo".
#[test]
fn no_refusal_tells_an_agent_to_use_a_terminal_or_type_sudo() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let ws = seed("st");
    let (_h, _g) = use_host(FakeHost::new());
    let (_, v) = sudo(&agent(&ws), &["systemctl", "restart", "nginx"]);
    let mut texts: Vec<String> = vec![v["message"].as_str().unwrap().to_string()];
    let (_h2, _g2) = use_host(FakeHost { exec_ok: false, ..FakeHost::new() });
    let (s, v) = sudo(&agent(&ws), &["systemctl", "restart", "nginx"]);
    assert_eq!((s, &v["code"]), (409, &json!(NO_ROOT_HELPER)), "{v}");
    texts.push(v["message"].as_str().unwrap().to_string());
    texts.extend([FENCED_MESSAGE, TEACH_MESSAGE, CARDS_OFF_MESSAGE].map(str::to_string));
    texts.extend(["x".repeat(CARD_ARGV_MAX + 1), "a\nb".into(), "caf\u{e9}".into(), "k2skn_abcdefghijklmnop".into()].iter().map(|l| not_cardable_why(l, "/").expect("not cardable").to_string()));
    texts.push(FENCED_FOLDER_MESSAGE.to_string());
    texts.push(whoami_text(&json!({ "root": "none", "fenced": false })));
    texts.push(helper_failure("busy").1.to_string());
    texts.push(whoami_text(&json!({ "root": "installs+cards", "fenced": false })));
    for t in &texts {
        let l = t.to_lowercase();
        assert!(!l.contains("terminal") && !l.contains("type sudo") && !l.contains("yourself"), "{t}");
    }
    assert!(TEACH_MESSAGE.contains("Ask with the line below"));
}

#[test]
fn the_switch_on_passes_through_and_writes_the_audit_row_first() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sp");
    h.status.lock().unwrap().nopasswd = true;
    let (s, v) = sudo(&agent(&ws), &["systemctl", "restart", "nginx"]);
    assert_eq!((s, &v["status"]), (200, &json!("passthrough")), "{v}");
    let pass: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["outcome"] == json!("passthrough")).collect();
    assert_eq!(pass.len(), 1);
    assert_eq!(pass[0]["detail"]["argv"], json!("systemctl restart nginx"));
    assert_eq!(pass[0]["detail"]["kind"], json!("switch"));
    // A NOPASSWD drop-in set outside K5 counts as on.
    {
        let mut st = h.status.lock().unwrap();
        st.nopasswd = false;
        st.nopasswd_outside = vec!["/etc/sudoers.d/50-k2-customer-sudo".into()];
    }
    assert_eq!(sudo(&agent(&ws), &["ls"]).1["status"], json!("passthrough"));
    assert!(h.runs().is_empty(), "pass-through runs nothing through the helper");
    // whoami says so.
    let r = handle(WHOAMI, &agent(&ws), false, b"", &HashMap::new(), "cell");
    let w: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(w, json!({ "fenced": false, "root": "passthrough", "nopasswd": "on-outside", "helper": true }));
}

#[test]
fn post_only_routes_answer_405_and_the_log_is_the_owners() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (_h, _g) = use_host(FakeHost::new());
    let ws = seed("s4");
    for p in POST_ROUTES {
        let r = handle(p, &Who::Owner, false, b"{}", &HashMap::new(), "tcp");
        assert_eq!(r.status, "405 Method Not Allowed", "{p}");
    }
    let r = handle(LOG, &agent(&ws), false, b"", &HashMap::new(), "cell");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    sudo(&agent(&ws), INSTALL);
    let r = handle(LOG, &Who::Owner, false, b"", &HashMap::new(), "tcp");
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert!(v["rows"].as_array().unwrap().iter().any(|r| r["detail"]["argv"] == json!("apt-get install -y jq")), "{v}");
}

// ── long installs: running, status, cancel, the lease ───────────────

/// A short clock for this thread: `running` after 50 ms, and the leases.
struct TimingGuard;

impl Drop for TimingGuard {
    fn drop(&mut self) {
        set_timing_for_test(None);
    }
}

fn quick(lease_unpolled_ms: u64, lease_polled_ms: u64) -> TimingGuard {
    set_timing_for_test(Some(Timing {
        first_wait: Duration::from_millis(50),
        lease_unpolled: Duration::from_millis(lease_unpolled_ms),
        lease_polled: Duration::from_millis(lease_polled_ms),
    }));
    TimingGuard
}

fn get(who: &Who, path: &str, q: &[(&str, &str)]) -> (u16, Value) {
    let params: HashMap<String, String> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let r = handle(path, who, false, b"", &params, "cell");
    let code: u16 = r.status[..3].parse().expect("status");
    (code, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn status_of(who: &Who, id: &str, wait: &str) -> (u16, Value) {
    get(who, STATUS, &[("id", id), ("wait", wait)])
}

/// Wait (at most 5 s) for `f`.
fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_long_install_answers_running_and_status_gives_its_end() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let _t = quick(60_000, 60_000);
    let (h, _g) = use_host(FakeHost::holding());
    let (me, other) = (seed("sl"), seed("sm"));
    let (s, v) = sudo(&agent(&me), INSTALL);
    assert_eq!((s, &v["status"], &v["approval"]), (200, &json!("running"), &json!("install")), "{v}");
    let id = v["id"].as_str().expect("id").to_string();
    assert!(rootexec::run_id_ok(&id), "{id}");
    until("the helper has it", || !h.runs().is_empty());
    assert_eq!(h.runs()[0].id, id, "the id is the helper's run");
    // Still running; another workspace never sees it.
    let (s, v) = status_of(&agent(&me), &id, "0");
    assert_eq!((s, &v["status"]), (200, &json!("running")), "{v}");
    assert_eq!(status_of(&agent(&other), &id, "0").0, 404);
    assert_eq!(status_of(&agent(&me), "rr_00000000000000ff", "0").0, 404, "an unknown id");
    assert_eq!(status_of(&agent(&me), &id, "soon").0, 400, "wait is whole seconds");
    assert!(rows(AUDIT_EVENT).iter().all(|r| r["outcome"] != json!("done")), "no done row while it runs");
    h.release();
    // The long-poll returns as soon as it's done: the same answer `run` gives.
    let (s, v) = status_of(&agent(&me), &id, "5");
    assert_eq!((s, &v["status"], &v["exit"], &v["clientGone"]), (200, &json!("done"), &json!(0), &json!(false)), "{v}");
    assert_eq!(status_of(&agent(&me), &id, "0").1["status"], json!("done"), "kept for a second read");
    // Done: nothing to cancel.
    assert_eq!(post(&agent(&me), CANCEL, json!({ "id": id })).0, 404);
    let done: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["outcome"] == json!("done")).collect();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0]["detail"]["id"], json!(id));
    assert!(h.stops.lock().unwrap().is_empty(), "nothing was stopped");
}

#[test]
fn cancel_stops_only_its_own_running_install() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let _t = quick(60_000, 60_000);
    let (h, _g) = use_host(FakeHost::holding());
    let (me, other) = (seed("sx"), seed("sy"));
    let (_, v) = sudo(&agent(&me), INSTALL);
    let id = v["id"].as_str().unwrap_or_else(|| panic!("running: {v}")).to_string();
    let (s, _) = post(&agent(&other), CANCEL, json!({ "id": id }));
    assert_eq!(s, 404, "another workspace's run is not found");
    assert!(!h.stopped(&id));
    let (s, v) = post(&agent(&me), CANCEL, json!({ "id": id }));
    assert_eq!((s, &v["status"]), (200, &json!("stopping")), "{v}");
    assert!(h.stopped(&id));
    let (s, v) = status_of(&agent(&me), &id, "5");
    assert_eq!((s, &v["status"], &v["stopped"]), (200, &json!("done"), &json!(true)), "{v}");
}

#[test]
fn a_client_gone_before_the_id_or_between_polls_is_stopped_by_its_lease() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let _t = quick(300, 900);
    let ws = seed("sn");
    // Never asked about again (Ctrl-C before the id reached the client).
    let (h, _g) = use_host(FakeHost::holding());
    let (_, v) = sudo(&agent(&ws), INSTALL);
    let id = v["id"].as_str().unwrap_or_else(|| panic!("running: {v}")).to_string();
    until("the unpolled run is stopped", || h.stopped(&id));
    until("its answer is in", || status_of(&agent(&ws), &id, "0").1["status"] == json!("done"));
    let (_, v) = status_of(&agent(&ws), &id, "0");
    assert_eq!((&v["stopped"], &v["clientGone"]), (&json!(true), &json!(true)), "{v}");
    let stopped: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["outcome"] == json!("stopped")).collect();
    assert_eq!(stopped.len(), 1, "{stopped:?}");
    assert_eq!(stopped[0]["detail"]["clientGone"], json!(true));
    // A client that polls keeps it past the short lease, then loses it
    // when the polls stop.
    let (h2, _g2) = use_host(FakeHost::holding());
    let (_, v) = sudo(&agent(&ws), INSTALL);
    let id2 = v["id"].as_str().unwrap_or_else(|| panic!("running: {v}")).to_string();
    assert_eq!(status_of(&agent(&ws), &id2, "0").1["status"], json!("running"));
    std::thread::sleep(Duration::from_millis(500));
    assert!(!h2.stopped(&id2), "polled: the short lease doesn't apply");
    assert_eq!(status_of(&agent(&ws), &id2, "0").1["status"], json!("running"));
    until("the polls stopped, so the run is stopped", || h2.stopped(&id2));
    until("its answer is in", || status_of(&agent(&ws), &id2, "0").1["status"] == json!("done"));
}

// ── the fence state for Settings ────────────────────────────────────

#[test]
fn a_person_reads_any_workspaces_fence_and_an_agent_only_its_own() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (_h, _g) = use_host(FakeHost::new());
    let (fenced, open) = (seed("sq"), seed("sr"));
    set_fence(&fenced, "fence");
    let (s, v) = get(&Who::Owner, WHOAMI, &[("workspace", &fenced.id)]);
    assert_eq!(s, 200, "{v}");
    assert_eq!((&v["workspace"], &v["fenced"], &v["isolationMode"], &v["root"]), (&json!(fenced.id), &json!(true), &json!("fence"), &json!("none")), "{v}");
    let (_, v) = get(&Who::Owner, WHOAMI, &[("workspace", &open.id)]);
    assert_eq!((&v["fenced"], &v["isolationMode"], &v["root"]), (&json!(false), &json!("off"), &json!("installs+cards")), "{v}");
    assert_eq!(get(&Who::Owner, WHOAMI, &[("workspace", "no-such-workspace")]).0, 404);
    // An agent names another workspace: it reads its own, never that one.
    let (_, v) = get(&agent(&open), WHOAMI, &[("workspace", &fenced.id)]);
    assert_eq!((v.get("workspace"), &v["fenced"]), (None, &json!(false)), "{v}");
}

// ── steward fixes (12-08): the narrowed install class, cards, paths ──

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("k2-sudo-{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).expect("dir");
    std::fs::canonicalize(&d).expect("canonical")
}

#[test]
fn only_repository_installs_by_name_run_with_no_card() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sn");
    for args in [
        &["dpkg", "-i", "./x.deb"][..],
        &["apt-get", "install", "-y", "./x.deb"],
        &["npm", "i", "-g", "--unsafe-perm", "x"],
        &["pip", "install", "-r", "requirements.txt"],
        &["cargo", "install", "ripgrep"],
        &["tee", "/etc/apt/sources.list.d/x.list"],
        &["add-apt-repository", "-y", "ppa:a/b"],
        &["snap", "install", "code"],
    ] {
        let (s, v) = sudo(&agent(&ws), args);
        assert_eq!((s, &v["code"]), (403, &json!(NEEDS_PERSON)), "{args:?} is a card now: {v}");
    }
    assert!(h.runs().is_empty(), "nothing ran without a card");
    // An install with any env word but DEBIAN_FRONTEND is a card too, the
    // words shown on it.
    let (s, v) = sudo(&agent(&ws), &["http_proxy=http://p:3128", "apt-get", "install", "-y", "jq"]);
    assert_eq!((s, &v["code"], &v["argv"]), (403, &json!(NEEDS_PERSON), &json!("env http_proxy=http://p:3128 apt-get install -y jq")), "{v}");
    for w in ["OPENSSL_CONF=/tmp/x.cnf", "PIP_INDEX_URL=https://x", "CC=/tmp/cc", "SSL_CERT_FILE=/tmp/c.pem", "HTTPS_PROXY=http://p"] {
        assert_eq!(sudo(&agent(&ws), &[w, "apt-get", "install", "-y", "jq"]).1["code"], json!(NEEDS_PERSON), "{w}");
    }
    assert!(h.runs().is_empty());
    // DEBIAN_FRONTEND alone: still an install, the word passed on.
    let (s, v) = sudo(&agent(&ws), &["DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "jq"]);
    assert_eq!((s, &v["approval"]), (200, &json!("install")), "{v}");
    let runs = h.runs();
    assert_eq!(runs[0].env, vec![("DEBIAN_FRONTEND".to_string(), "noninteractive".to_string())]);
    assert!(runs[0].check().is_ok(), "the helper takes it: {:?}", runs[0].check());
}

#[test]
fn a_character_outside_printable_ascii_never_goes_on_a_card() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sx");
    // Right-to-left override, zero-width space, an accent, a full-width
    // slash, an emoji: none a control character, so a card took them
    // before. An escape and a tab too.
    for word in ["/etc/\u{202e}fdsa", "rm\u{200b}", "caf\u{e9}", "\u{ff0f}etc", "\u{1f600}", "a\u{1b}[8m", "a\tb"] {
        let body = json!({ "args": ["tee", word], "cwd": "/" });
        let (s, v) = post(&agent(&ws), RUN, body.clone());
        assert_eq!((s, &v["code"]), (403, &json!(NOT_CARDABLE)), "{word:?}: {v}");
        assert!(v.get("argv").is_none(), "no line to copy: {v}");
        let p = ask_line(&ws, &body, &v);
        assert!(p.get("command").is_none(), "no Ask-with line for {word:?}: {p}");
    }
    // A folder outside plain ASCII: the same.
    let (_, v) = post(&agent(&ws), RUN, json!({ "args": ["systemctl", "restart", "x"], "cwd": "/srv/caf\u{e9}" }));
    assert_eq!(v["code"], json!(NOT_CARDABLE), "{v}");
    assert!(h.runs().is_empty());
    // Markdown and HTML are printable ASCII: they go on the card word for
    // word (every surface draws them as text: sudo_run_tests).
    let args = ["tee", "**/etc/motd**", "<img src=x onerror=alert(1)>", "[ok](javascript:alert(1))", "`id`"];
    let (s, v) = sudo(&agent(&ws), &args);
    assert_eq!((s, &v["code"]), (403, &json!(NEEDS_PERSON)), "{v}");
    let line = v["argv"].as_str().expect("argv");
    assert_eq!(rootexec::parse_argv_line(line), Some(args.iter().map(|s| s.to_string()).collect()), "{line}");
}

#[test]
fn a_path_in_the_argv_inside_a_fenced_folder_is_refused_like_the_cwd() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let (me, fenced) = (seed("sa"), seed("sb"));
    let dir = temp_dir("fenced");
    std::fs::create_dir_all(dir.join("keys")).expect("dir");
    set_path(&fenced, dir.to_str().unwrap());
    set_fence(&fenced, "fence");
    let outside = temp_dir("outside");
    let link = outside.join("into");
    k2_core::test_env::symlink(&dir, &link).expect("link");
    let d = dir.to_str().unwrap().to_string();
    let name = dir.file_name().unwrap().to_str().unwrap().to_string();
    let cases: Vec<(Vec<String>, String)> = vec![
        (vec!["cat".into(), format!("{d}/keys/id")], "/".into()),
        (vec!["cp".into(), "/etc/shadow".into(), format!("{d}/x")], "/".into()),
        (vec!["dd".into(), "if=/dev/zero".into(), format!("of={d}/x")], "/".into()),
        (vec!["tool".into(), format!("--out={d}/x")], "/".into()),
        (vec![format!("CONF={d}/c"), "systemctl".into(), "restart".into(), "x".into()], "/".into()),
        // Through a link, and relative from the cwd.
        (vec!["cat".into(), format!("{}/keys/id", link.display())], "/".into()),
        (vec!["cat".into(), format!("../{name}/keys/id")], outside.to_str().unwrap().to_string()),
    ];
    for (args, cwd) in &cases {
        let (s, v) = post(&agent(&me), RUN, json!({ "args": args, "cwd": cwd }));
        assert_eq!((s, &v["code"]), (403, &json!(CWD_IN_FENCED)), "{args:?}: {v}");
    }
    assert!(h.runs().is_empty(), "nothing ran");
    // At the click too (a folder fenced after the ask).
    let argv: Vec<String> = vec!["cat".into(), format!("{d}/keys/id")];
    assert!(card_blocked(&me.id, &argv, "/").is_some());
    // Off the fence: the same command is a card again.
    set_fence(&fenced, "off");
    assert!(card_blocked(&me.id, &argv, "/").is_none());
    let (_, v) = post(&agent(&me), RUN, json!({ "args": argv, "cwd": "/" }));
    assert_eq!(v["code"], json!(NEEDS_PERSON), "{v}");
    std::fs::remove_file(&link).expect("cleanup link");
    std::fs::remove_dir_all(&dir).expect("cleanup");
    std::fs::remove_dir_all(&outside).expect("cleanup");
}

#[test]
fn a_fenced_workspace_with_no_folder_fails_closed() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let (me, odd) = (seed("se"), seed("sf"));
    set_fence(&odd, "fence");
    for path in ["", "  ", "relative/x"] {
        set_path(&odd, path);
        let (s, v) = sudo(&agent(&me), INSTALL);
        assert_eq!((s, &v["code"]), (403, &json!(CWD_IN_FENCED)), "{path:?}: {v}");
        let refused: Vec<Value> = rows(AUDIT_EVENT).into_iter().filter(|r| r["detail"]["code"] == json!(CWD_IN_FENCED)).collect();
        assert_eq!(refused.last().expect("row")["detail"]["fencedWorkspace"], json!(odd.id), "the row names it");
    }
    assert!(h.runs().is_empty());
    // Its fence off: nothing to place, root works again.
    set_fence(&odd, "off");
    assert_eq!(sudo(&agent(&me), INSTALL).0, 200);
}

#[test]
fn the_helper_gets_the_real_folder_not_the_link() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sl");
    let real = temp_dir("real");
    let outside = temp_dir("links");
    let link = outside.join("here");
    k2_core::test_env::symlink(&real, &link).expect("link");
    let (s, v) = post(&agent(&ws), RUN, json!({ "args": INSTALL, "cwd": link }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(h.runs()[0].cwd, real.to_str().unwrap(), "resolved before the helper opens it (never following a link)");
    // With the checked folder's device and inode: the helper runs only in it.
    let r0 = &h.runs()[0];
    assert_eq!(Some((r0.cwd_dev, r0.cwd_ino)), folder_ident(real.to_str().unwrap()));
    // A card's refusal names the real folder too: what the person approves.
    let (_, v) = post(&agent(&ws), RUN, json!({ "args": ["systemctl", "restart", "x"], "cwd": link }));
    assert_eq!(v["cwd"], json!(real.to_str().unwrap()), "{v}");
    std::fs::remove_file(&link).expect("cleanup link");
    std::fs::remove_dir_all(&real).expect("cleanup");
    std::fs::remove_dir_all(&outside).expect("cleanup");
}

#[test]
fn exec_is_asked_only_of_a_helper_that_compares_the_checked_folder() {
    let v = |ns: Value| Some(json!({ "protocol": 25, "namespaces": ns }));
    assert!(offers(v(json!({ "exec": true, "execcwd": true })).as_ref(), "exec"));
    // A helper with exec alone would refuse cwd_dev/cwd_ino: not asked.
    assert!(!offers(v(json!({ "exec": true })).as_ref(), "exec"));
    assert!(!offers(v(json!({ "exec": true, "execcwd": false })).as_ref(), "exec"));
    assert!(!offers(None, "exec"));
    // Other features stand on their own flag.
    assert!(offers(v(json!({ "login": true })).as_ref(), "login"));
}

#[test]
fn a_nopasswd_rule_only_sudo_itself_shows_counts_as_on() {
    let _db = k2_core::db::scoped_for_test();
    let _e = env();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("su");
    h.status.lock().unwrap().sudo_l_nopasswd_all = Some(true);
    let (s, v) = sudo(&agent(&ws), &["systemctl", "restart", "nginx"]);
    assert_eq!((s, &v["status"]), (200, &json!("passthrough")), "{v}");
    let st = h.status.lock().unwrap().clone();
    assert_eq!(nopasswd_word(Some(&st)), "on-outside");
    h.status.lock().unwrap().sudo_l_nopasswd_all = Some(false);
    assert_eq!(sudo(&agent(&ws), &["systemctl", "restart", "nginx"]).1["code"], json!(NEEDS_PERSON));
    h.status.lock().unwrap().sudo_l_nopasswd_all = None;
    let st = h.status.lock().unwrap().clone();
    assert_eq!(nopasswd_word(Some(&st)), "off");
}

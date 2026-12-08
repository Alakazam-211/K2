//! vault-ssh-passport: the passport agent over the wire. Each test serves
//! its own socket (a short path under /tmp) with its own roots, so tests
//! in parallel never share a registry; the vault is the test binary's.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use k2_vault::ssh_agent::{self as proto, client, testkeys, AgentKey};
use k2_vault::{Actor, AuditQuery, Delivery, Kind, LocalVault, Namespace, PutRequest, Requester, Scope, SecretBytes, SecretMeta, SecretStore, Selector};
use parking_lot::Mutex;

use super::*;

fn put_key(v: &LocalVault, ws: &str, name: &str, key: &str, d: Delivery) -> SecretMeta {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws), name, Kind::SshKey);
    r.default_delivery = Some(d);
    v.put(r, SecretBytes::from_slice(key.as_bytes()), &Actor::Owner).expect("put ssh key").meta
}

fn blob_of_secret(v: &LocalVault, m: &SecretMeta) -> Vec<u8> {
    let r = v.resolve(&Selector::Id(m.id.clone()), k2_vault::Use::System, &Requester::System("test".into())).expect("resolve");
    AgentKey::parse(r.value.expose()).expect("parse").public_blob()
}

fn ws() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn me() -> i64 {
    i64::from(std::process::id())
}

fn session_root(ws: &str, sid: &str, pid: i64) -> Root {
    Root {
        workspace_id: ws.into(),
        kind: RootKind::Session { session_id: sid.into() },
        process: crate::session_liveness::process_key(pid).expect("the OS keys a live process"),
    }
}

fn job_root(ws: &str, run: &str, pid: i64) -> Root {
    Root {
        workspace_id: ws.into(),
        kind: RootKind::Job { run: run.into(), job_id: uuid::Uuid::new_v4().to_string(), name: "deploy".into() },
        process: crate::session_liveness::process_key(pid).expect("the OS keys a live process"),
    }
}

/// One served passport agent with roots of its own.
struct Agent {
    h: Handle,
    dir: std::path::PathBuf,
    sock: std::path::PathBuf,
    roots: Arc<Mutex<Roots>>,
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.h.stop();
        let _ = std::fs::remove_file(&self.sock);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

fn agent(tuning: Tuning) -> Agent {
    let dir = std::path::PathBuf::from(format!("/tmp/k2pa-{}", k2_vault::crypto::base62(10)));
    let sock = dir.join(SOCK_NAME);
    let roots = Arc::new(Mutex::new(Roots::default()));
    let r2 = roots.clone();
    let resolver: PeerResolver =
        Arc::new(move |pid| r2.lock().resolve(pid, |k| crate::session_liveness::process_alive(k.pid, k.start), parent_pid));
    let h = start_at(&sock, resolver, tuning).expect("start the passport agent");
    Agent { h, dir, sock, roots }
}

struct Client {
    s: UnixStream,
}

impl Client {
    fn connect(sock: &std::path::Path) -> Client {
        let s = UnixStream::connect(sock).expect("connect to the passport agent");
        s.set_read_timeout(Some(Duration::from_secs(20))).expect("timeout");
        Client { s }
    }

    /// One request; `None`: the agent closed the connection.
    fn call(&mut self, payload: &[u8]) -> Option<Vec<u8>> {
        if self.s.write_all(&proto::frame(payload)).is_err() {
            return None;
        }
        let mut len = [0u8; 4];
        match self.s.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe) => {
                return None
            }
            Err(e) => panic!("read failed with {e:?} (a timeout is not a close)"),
        }
        let mut buf = vec![0u8; u32::from_be_bytes(len) as usize];
        self.s.read_exact(&mut buf).expect("a whole reply");
        Some(buf)
    }

    fn names(&mut self) -> Vec<String> {
        let r = self.call(&client::identities()).expect("identities answer");
        let mut n: Vec<String> = client::parse_identities(&r).expect("well-formed").into_iter().map(|(_, n)| n).collect();
        n.sort();
        n
    }

    fn blob(&mut self, name: &str) -> Vec<u8> {
        let r = self.call(&client::identities()).expect("identities answer");
        client::parse_identities(&r).expect("well-formed").into_iter().find(|(_, n)| n == name).unwrap_or_else(|| panic!("{name} not listed")).0
    }

    fn sign(&mut self, blob: &[u8], data: &[u8]) -> Option<Vec<u8>> {
        let r = self.call(&client::sign(blob, data, 0)).expect("sign answer");
        client::parse_sign(&r).expect("well-formed sign answer")
    }
}

fn sign_rows(v: &LocalVault, actor: &str) -> Vec<(Option<String>, String)> {
    v.flush_rollups();
    v.audit(&AuditQuery { limit: Some(5000), ..Default::default() }, &Actor::Owner)
        .expect("audit")
        .into_iter()
        .filter(|r| r.action == "sign" && r.actor == actor)
        .map(|r| (r.secret_id, r.outcome))
        .collect()
}

// ── resolving a connection's identity ──────────────────────────────────

#[test]
fn resolve_walks_to_the_nearest_live_root() {
    let key = |pid| ProcessKey { pid, start: 1000 + pid };
    let parents: HashMap<i64, i64> = [(100, 50), (50, 10), (10, 1), (7, 7)].into_iter().collect();
    let parent = |p: i64| parents.get(&p).copied();
    let mut roots = Roots::default();
    roots.note(Root { workspace_id: "A".into(), kind: RootKind::Session { session_id: "sa".into() }, process: key(10) });
    roots.note(Root { workspace_id: "B".into(), kind: RootKind::Session { session_id: "sb".into() }, process: key(50) });
    let all_alive = |_: &ProcessKey| true;
    assert_eq!(roots.resolve(Some(100), all_alive, parent).tag, "sb", "the nearest root wins");
    assert_eq!(roots.resolve(Some(10), all_alive, parent).tag, "sa", "a root's own process is its");
    // B's process is gone and its pid was reused: never trusted, the walk goes on.
    let b_gone = |k: &ProcessKey| k.pid != 50;
    assert_eq!(roots.resolve(Some(100), b_gone, parent).tag, "sa");
    // Nothing above: no identity. A pid that is its own parent stops.
    assert!(roots.resolve(Some(7), all_alive, parent).who.is_empty());
    assert!(roots.resolve(None, all_alive, parent).who.is_empty());
    assert!(roots.resolve(Some(1), all_alive, parent).who.is_empty());
    // A session re-noted at a new process moves; a forgotten one goes.
    roots.note(Root { workspace_id: "A".into(), kind: RootKind::Session { session_id: "sa".into() }, process: key(100) });
    assert_eq!(roots.len(), 2);
    roots.forget("sa");
    roots.forget("sb");
    assert!(roots.resolve(Some(100), all_alive, parent).who.is_empty());
}

#[test]
fn a_job_root_holds_its_grants_and_its_workspaces_own_keys() {
    let r = Root {
        workspace_id: "W".into(),
        kind: RootKind::Job { run: "job-1".into(), job_id: "j".into(), name: "deploy".into() },
        process: ProcessKey { pid: 9, start: 9 },
    };
    let p = r.peer();
    assert_eq!(p.who.len(), 2);
    assert!(matches!(&p.who[0], Requester::Job { job_id, .. } if job_id == "j"));
    assert!(matches!(&p.who[1], Requester::Session { workspace_id, session_id: None } if workspace_id == "W"));
    assert_eq!(p.label, "job:W/deploy");
    assert_eq!(p.tag, "job-1");
    assert!(p.at_least);
}

// ── over the wire ──────────────────────────────────────────────────────

#[test]
fn a_session_lists_and_signs_with_its_own_keys() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let a = agent(Tuning::default());
    let (wa, wb) = (ws(), ws());
    put_key(&v, &wa, "A_AGENT", &testkeys::ed25519(), Delivery::Agent);
    put_key(&v, &wa, "A_FILE", &testkeys::ed25519(), Delivery::File);
    put_key(&v, &wa, "A_FETCH", &testkeys::ed25519(), Delivery::Fetch);
    put_key(&v, &wb, "B_AGENT", &testkeys::ed25519(), Delivery::Agent);
    let sid = uuid::Uuid::new_v4().to_string();
    a.roots.lock().note(session_root(&wa, &sid, me()));

    let mut c = Client::connect(&a.sock);
    assert_eq!(c.names(), vec!["A_AGENT", "A_FILE"], "its keys at agent or above; never another workspace's");
    let blob = c.blob("A_AGENT");
    let sig = c.sign(&blob, b"login").expect("signed");
    assert!(proto::verify_blob(&blob, b"login", &sig));
    let label = format!("session:{wa}/{sid}");
    assert!(sign_rows(&v, &label).iter().any(|(s, o)| s.is_some() && o == "ok"), "the signature is audited under the session");
}

#[test]
fn a_job_run_uses_its_workspaces_own_keys_with_no_grant() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let a = agent(Tuning::default());
    let w = ws();
    let own = put_key(&v, &w, "OWN_KEY", &testkeys::ed25519(), Delivery::Agent);
    let run = format!("job-{}", uuid::Uuid::new_v4());
    let root = job_root(&w, &run, me());
    let label = root.peer().label;
    a.roots.lock().note(root);
    let mut c = Client::connect(&a.sock);
    assert_eq!(c.names(), vec!["OWN_KEY"], "no job: grant, still its own key");
    let blob = c.blob("OWN_KEY");
    let sig = c.sign(&blob, b"deploy").expect("signed");
    assert!(proto::verify_blob(&blob, b"deploy", &sig));
    assert!(
        sign_rows(&v, &label).iter().any(|(s, o)| s.as_deref() == Some(own.id.as_str()) && o == "ok"),
        "the audit names the job run, not the workspace"
    );
}

/// Bite 1: agent B's process never reaches agent A's key, whatever it asks.
#[test]
fn another_agents_process_cannot_use_a_key() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let a = agent(Tuning::default());
    let (wa, wb) = (ws(), ws());
    let ka = put_key(&v, &wa, "A_ONLY", &testkeys::ed25519(), Delivery::Agent);
    put_key(&v, &wb, "B_ONLY", &testkeys::ed25519(), Delivery::Agent);
    let a_blob = blob_of_secret(&v, &ka);
    // Agent A is live too, in a process beside this one (never above it).
    let mut a_proc = std::process::Command::new("sleep").arg("60").spawn().expect("spawn sleep");
    let a_pid = i64::from(a_proc.id());
    let deadline = Instant::now() + Duration::from_secs(2);
    while crate::session_liveness::process_key(a_pid).is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    a.roots.lock().note(session_root(&wa, &uuid::Uuid::new_v4().to_string(), a_pid));
    let sb = uuid::Uuid::new_v4().to_string();
    a.roots.lock().note(session_root(&wb, &sb, me()));

    let mut c = Client::connect(&a.sock);
    assert_eq!(c.names(), vec!["B_ONLY"], "B lists B's keys only");
    assert_eq!(c.sign(&a_blob, b"steal"), None, "A's key never signs for B");
    let b_label = format!("session:{wb}/{sb}");
    assert!(sign_rows(&v, &b_label).iter().any(|(_, o)| o == "deny:not_granted"), "the refusal is audited under B");
    assert!(
        !v.audit(&AuditQuery { secret_id: Some(ka.id.clone()), ..Default::default() }, &Actor::Owner)
            .expect("audit")
            .iter()
            .any(|r| r.action == "sign" && r.outcome == "ok"),
        "A's key signed nothing"
    );

    // No root above this process (A's is still live beside it): nothing
    // listed, nothing signed, audited.
    a.roots.lock().forget(&sb);
    let mut c = Client::connect(&a.sock);
    let names = c.names();
    let signed = c.sign(&a_blob, b"steal");
    let _ = a_proc.kill();
    let _ = a_proc.wait();
    assert!(names.is_empty(), "a process that is no agent's holds no keys: {names:?}");
    assert_eq!(signed, None, "nor signs with a live agent's key");
    assert!(sign_rows(&v, NO_IDENTITY).iter().any(|(_, o)| o == "deny:no_identity"));
}

/// The child half of [`the_private_key_never_reaches_a_log`]: the whole
/// passport-agent path (an import through the route, a listing, a
/// signature, refusals) in a process of its own, so the parent reads
/// everything it wrote. The key comes from the parent (a throwaway test
/// key). Ignored unless `K2_PA_LOGKEY` is set.
#[test]
#[ignore = "run as a child of the_private_key_never_reaches_a_log"]
fn child_runs_the_passport_path() {
    let Some(pem) = std::env::var_os("K2_PA_LOGKEY") else { return };
    let pem = pem.into_string().expect("utf8");
    crate::test_support::with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        child_passport_path(&pem);
    });
}

fn child_passport_path(pem: &str) {
    let v = super::super::ensure_test_vault();
    let a = agent(Tuning::default());
    let w = ws();
    let caller = crate::vault::actor::VaultCaller {
        actor: Actor::Agent(k2_vault::AgentActor { workspace_id: w.clone(), session_id: Some("s".into()), shell: false, vault_manage: false }),
        channel: crate::vault::actor::Channel::Plain,
        session_id: Some("s".into()),
    };
    let b64 = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(pem.as_bytes())
    };
    let body = serde_json::json!({ "name": "LOG_KEY", "valueB64": b64 }).to_string();
    let r = crate::vault_sshkey_routes::handle(&v, crate::vault_sshkey_routes::IMPORT, &caller, body.as_bytes(), &HashMap::new());
    println!("import answered {} {}", r.status, r.body);
    assert!(r.status.starts_with("200"), "{}", r.body);
    let again = crate::vault_sshkey_routes::handle(&v, crate::vault_sshkey_routes::IMPORT, &caller, body.as_bytes(), &HashMap::new());
    println!("again answered {} {}", again.status, again.body);
    // Not a key (a changed copy of the key itself can still parse as the same key).
    let bad = serde_json::json!({ "name": "BAD", "valueB64": "bm90IGEga2V5Cg==" }).to_string();
    let r = crate::vault_sshkey_routes::handle(&v, crate::vault_sshkey_routes::IMPORT, &caller, bad.as_bytes(), &HashMap::new());
    println!("bad answered {} {}", r.status, r.body);
    assert!(r.status.starts_with("400"), "not a key is refused: {}", r.body);
    a.roots.lock().note(session_root(&w, "s", me()));
    let mut c = Client::connect(&a.sock);
    let blob = c.blob("LOG_KEY");
    assert!(c.sign(&blob, b"x").is_some());
    assert_eq!(c.sign(b"junk", b"x"), None);
    a.roots.lock().forget("s");
    assert_eq!(Client::connect(&a.sock).sign(&blob, b"x"), None);
    v.flush_rollups();
    println!("audit {:?}", v.audit(&AuditQuery { limit: Some(5000), ..Default::default() }, &Actor::Owner).expect("audit"));
    println!("K2PA-DONE|");
}

/// Bite 2's log half: the passport path's whole output (stdout, stderr:
/// every log line the daemon code writes) holds no part of the key.
#[test]
fn the_private_key_never_reaches_a_log() {
    let pem = testkeys::ed25519();
    let o = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "vault::passport_agent::tests::child_runs_the_passport_path", "--ignored", "--nocapture", "--test-threads=1"])
        .env("K2_PA_LOGKEY", &pem)
        .output()
        .expect("run the child");
    let all = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success() && all.contains("K2PA-DONE|"), "the child failed: {all}");
    let b64 = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(pem.as_bytes())
    };
    let mut needles: Vec<String> = pem.lines().filter(|l| !l.starts_with("-----") && l.len() >= 16).map(String::from).collect();
    needles.push(b64[..40].to_string());
    needles.push(b64[b64.len() - 40..].to_string());
    for n in &needles {
        assert!(!all.contains(n.as_str()), "a piece of the private key is in the output: {n}");
    }
}

/// The child half of [`a_child_process_is_its_sessions`]: list the keys at
/// `$K2_PA_SOCK` and print their names. Ignored unless that is set.
#[test]
#[ignore = "run as a child of a_child_process_is_its_sessions"]
fn child_lists_the_agent() {
    let Some(sock) = std::env::var_os("K2_PA_SOCK") else { return };
    let mut c = Client::connect(std::path::Path::new(&sock));
    // libtest prints its own "test … " before this on the same line.
    println!("K2PA-NAMES:{}|", c.names().join(","));
}

fn child_names(sock: &std::path::Path) -> String {
    let o = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "vault::passport_agent::tests::child_lists_the_agent", "--ignored", "--nocapture", "--test-threads=1"])
        .env("K2_PA_SOCK", sock)
        .output()
        .expect("run the child");
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "child failed: {out}\n{}", String::from_utf8_lossy(&o.stderr));
    let at = out.find("K2PA-NAMES:").unwrap_or_else(|| panic!("child printed no names: {out}")) + "K2PA-NAMES:".len();
    let rest = &out[at..];
    rest[..rest.find('|').unwrap_or_else(|| panic!("the names line has no end: {out}"))].to_string()
}

/// A process the session started (here: a child of the session's root)
/// is that session's; a process beside it isn't.
#[test]
fn a_child_process_is_its_sessions() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let a = agent(Tuning::default());
    let w = ws();
    put_key(&v, &w, "CHILD_KEY", &testkeys::ed25519(), Delivery::Agent);
    let sid = uuid::Uuid::new_v4().to_string();
    a.roots.lock().note(session_root(&w, &sid, me()));
    assert_eq!(child_names(&a.sock), "CHILD_KEY", "the root's child is the session's");

    // The root is a sibling process now: the child is no one's.
    let mut sibling = std::process::Command::new("sleep").arg("60").spawn().expect("spawn sleep");
    let pid = i64::from(sibling.id());
    let deadline = Instant::now() + Duration::from_secs(2);
    while crate::session_liveness::process_key(pid).is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    a.roots.lock().note(session_root(&w, &sid, pid));
    let names = child_names(&a.sock);
    let _ = sibling.kill();
    let _ = sibling.wait();
    assert_eq!(names, "", "a process outside the session's tree holds none of its keys");
}

/// `n` connections at once (released together), each listing and signing
/// with `name`; the failures.
fn burst(sock: &std::path::Path, name: &str, n: usize) -> Vec<String> {
    let gate = Arc::new(Barrier::new(n));
    let workers: Vec<_> = (0..n)
        .map(|i| {
            let (gate, sock, name) = (gate.clone(), sock.to_path_buf(), name.to_string());
            std::thread::spawn(move || -> Result<(), String> {
                gate.wait();
                let mut c = Client::connect(&sock);
                let r = c.call(&client::identities()).ok_or("closed at the listing")?;
                let ids = client::parse_identities(&r).map_err(|e| format!("listing: {e:?}"))?;
                let blob = ids.into_iter().find(|(_, n)| *n == name).ok_or("not listed")?.0;
                let data = format!("burst {i}");
                let sig = c.sign(&blob, data.as_bytes()).ok_or("refused")?;
                proto::verify_blob(&blob, data.as_bytes(), &sig).then_some(()).ok_or_else(|| "bad signature".to_string())
            })
        })
        .collect();
    workers.into_iter().enumerate().filter_map(|(i, w)| w.join().expect("worker").err().map(|e| format!("{i}: {e}"))).collect()
}

/// Bite 3: 64 parallel logins all sign (K2 Web lost 21 of 40 first tries
/// to the old refusal at 32), and through 16 slots they queue, not fail.
#[test]
fn sixty_four_parallel_signs_all_succeed() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let w = ws();
    put_key(&v, &w, "BURST_KEY", &testkeys::ed25519(), Delivery::Agent);
    for tuning in [Tuning::default(), Tuning { max_conns: 16, queue_max: 256, queue_wait: Duration::from_secs(15) }] {
        let a = agent(tuning);
        let sid = uuid::Uuid::new_v4().to_string();
        a.roots.lock().note(session_root(&w, &sid, me()));
        let failed = burst(&a.sock, "BURST_KEY", 64);
        assert!(failed.is_empty(), "{} of 64 failed with {tuning:?}: {failed:#?}", failed.len());
        let label = format!("session:{w}/{sid}");
        let rows = sign_rows(&v, &label);
        assert!(!rows.iter().any(|(_, o)| o.starts_with("deny:")), "nothing refused: {rows:?}");
    }
}

/// Past the served slots and the queue a connection is closed at once; a
/// queued one that waits past the queue wait is closed; both audited.
#[test]
fn past_the_queue_a_connection_is_closed_and_audited() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let w = ws();
    put_key(&v, &w, "Q_KEY", &testkeys::ed25519(), Delivery::Agent);
    let a = agent(Tuning { max_conns: 2, queue_max: 1, queue_wait: Duration::from_millis(500) });
    a.roots.lock().note(session_root(&w, &uuid::Uuid::new_v4().to_string(), me()));
    let before = sign_rows(&v, "passport-agent").iter().filter(|(_, o)| o == "deny:agent_busy").count();
    let mut held: Vec<Client> = (0..2).map(|_| Client::connect(&a.sock)).collect();
    for c in &mut held {
        assert_eq!(c.names(), vec!["Q_KEY"], "served");
    }
    // Queued: connected, not answered yet.
    let mut queued = Client::connect(&a.sock);
    queued.s.write_all(&proto::frame(&client::identities())).expect("write");
    std::thread::sleep(Duration::from_millis(100));
    // Past the queue: closed at once.
    let mut over = Client::connect(&a.sock);
    assert_eq!(over.call(&client::identities()), None, "past slots and queue: closed");
    // The queued one waited past its wait: closed.
    let mut b = [0u8; 1];
    let t0 = Instant::now();
    let n = queued.s.read(&mut b).unwrap_or(0);
    assert_eq!(n, 0, "the queued connection is closed when its wait runs out");
    assert!(t0.elapsed() < Duration::from_secs(5));
    // A freed slot serves the next one.
    drop(held.pop());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(Client::connect(&a.sock).names(), vec!["Q_KEY"]);
    let after = sign_rows(&v, "passport-agent").iter().filter(|(_, o)| o == "deny:agent_busy").count();
    assert!(after > before, "busy refusals are audited ({before} → {after})");

    // A queued connection is served when a slot frees within its wait.
    let mut waiting = Client::connect(&a.sock);
    waiting.s.write_all(&proto::frame(&client::identities())).expect("write");
    std::thread::sleep(Duration::from_millis(100));
    drop(held);
    let mut len = [0u8; 4];
    waiting.s.read_exact(&mut len).expect("served after the slot freed");
}

/// The private key never leaves the vault: not on the wire, not in a file
/// beside the socket, not in the vault dir in the clear, not in the audit.
#[test]
fn the_private_key_is_never_on_the_wire_or_on_disk() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let a = agent(Tuning::default());
    let w = ws();
    let pem = testkeys::ed25519();
    put_key(&v, &w, "SECRET_KEY", &pem, Delivery::Agent);
    let sid = uuid::Uuid::new_v4().to_string();
    a.roots.lock().note(session_root(&w, &sid, me()));
    let mut c = Client::connect(&a.sock);
    let mut wire = c.call(&client::identities()).expect("listing");
    let blob = c.blob("SECRET_KEY");
    wire.extend(c.call(&client::sign(&blob, b"x", 0)).expect("sign"));
    wire.extend(c.call(&client::sign(b"junk", b"x", 0)).expect("refusal"));
    // The PEM body lines, and the raw private bytes inside them.
    let body: Vec<String> = pem.lines().filter(|l| !l.starts_with("-----") && l.len() >= 16).map(String::from).collect();
    assert!(!body.is_empty());
    let raw: Vec<u8> = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(body.concat()).expect("pem body")
    };
    // The last 64 bytes of the OpenSSH blob hold the private half.
    let private_tail = &raw[raw.len().saturating_sub(96)..raw.len().saturating_sub(32)];
    let contains = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    assert!(!contains(&wire, private_tail), "private bytes on the wire");
    let mut files = vec![];
    let mut stack = vec![a.dir.clone(), v.dir().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let m = std::fs::symlink_metadata(&p).expect("meta");
            if m.is_dir() {
                stack.push(p);
            } else if m.is_file() {
                files.push(p);
            }
        }
    }
    assert!(!files.is_empty(), "the vault dir has files to check");
    for f in files {
        let bytes = std::fs::read(&f).unwrap_or_default();
        assert!(!contains(&bytes, private_tail), "private bytes in {}", f.display());
        for l in &body {
            assert!(!contains(&bytes, l.as_bytes()), "a PEM line in {}", f.display());
        }
    }
    v.flush_rollups();
    let audit = format!("{:?}", v.audit(&AuditQuery { limit: Some(5000), ..Default::default() }, &Actor::Owner).expect("audit"));
    for l in &body {
        assert!(!audit.contains(l.as_str()), "a PEM line in the audit");
    }
}

#[test]
fn the_socket_path_is_stable_per_vault_and_short() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let ns = super::super::ssh_agent::namespace(&v);
    let p = sock_path(&ns).expect("a path");
    assert_eq!(sock_path(&ns), Some(p.clone()), "the same path every time");
    assert!(p.as_os_str().len() <= super::super::ssh_agent::MAX_SOCK_PATH);
    assert!(p.to_string_lossy().contains(&ns), "this vault's namespace: {}", p.display());
    assert!(p.ends_with(SOCK_NAME));
}

// ── the connecting process must still be the one that connected ───────

#[test]
fn a_pid_that_exited_or_was_reused_gets_no_keys() {
    let peer = Root {
        workspace_id: "W".into(),
        kind: RootKind::Session { session_id: "s".into() },
        process: ProcessKey { pid: 9, start: 9 },
    }
    .peer();
    use super::super::ssh_agent::confirm_peer;
    assert_eq!(confirm_peer(Some((42, 1000)), Some(1000), peer.clone()).expect("same process").tag, "s");
    let reused = confirm_peer(Some((42, 1000)), Some(2000), peer.clone()).expect_err("pid 42 is another process now");
    assert!(reused.who.is_empty() && reused.label == NO_IDENTITY);
    assert!(confirm_peer(Some((42, 1000)), None, peer.clone()).is_err(), "it exited");
    assert!(confirm_peer(None, Some(1000), peer).is_err(), "no start key at accept: nothing to hold it to");
    assert!(confirm_peer(None, None, no_identity()).is_ok(), "no identity stays no identity, not a refusal");
}

/// The child half of [`a_queued_connection_from_a_gone_process_is_refused`]:
/// connect, send a listing, and exit at once.
#[test]
#[ignore = "run as a child of a_queued_connection_from_a_gone_process_is_refused"]
fn child_connects_and_exits() {
    let Some(sock) = std::env::var_os("K2_PA_SOCK") else { return };
    let mut s = UnixStream::connect(std::path::Path::new(&sock)).expect("connect");
    s.write_all(&proto::frame(&client::identities())).expect("write");
    println!("K2PA-SENT|");
}

/// A connection waits in the queue while the process that made it exits:
/// whatever its walk says (here a resolver that always finds a session,
/// as a walk from a reused pid could), it gets no identity, audited.
#[test]
fn a_queued_connection_from_a_gone_process_is_refused() {
    let _env = k2_core::test_env::lock();
    let v = super::super::ensure_test_vault();
    let w = ws();
    put_key(&v, &w, "GONE_KEY", &testkeys::ed25519(), Delivery::Agent);
    let dir = std::path::PathBuf::from(format!("/tmp/k2pa-{}", k2_vault::crypto::base62(10)));
    let sock = dir.join(SOCK_NAME);
    let sid = uuid::Uuid::new_v4().to_string();
    let found = session_root(&w, &sid, me()).peer();
    let resolver: PeerResolver = Arc::new(move |_pid| found.clone());
    let h = start_at(&sock, resolver, Tuning { max_conns: 1, queue_max: 4, queue_wait: Duration::from_secs(10) }).expect("start");
    let before = sign_rows(&v, NO_IDENTITY).iter().filter(|(_, o)| o == "deny:peer_gone").count();
    // This process is still here: its connection is served, and holds the one slot.
    let mut held = Client::connect(&sock);
    assert_eq!(held.names(), vec!["GONE_KEY"]);
    let o = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "vault::passport_agent::tests::child_connects_and_exits", "--ignored", "--nocapture", "--test-threads=1"])
        .env("K2_PA_SOCK", &sock)
        .output()
        .expect("run the child");
    assert!(String::from_utf8_lossy(&o.stdout).contains("K2PA-SENT|"), "the child didn't connect: {o:?}");
    // The child is gone; its connection gets the slot now.
    drop(held);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut after = before;
    while after == before && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        after = sign_rows(&v, NO_IDENTITY).iter().filter(|(_, o)| o == "deny:peer_gone").count();
    }
    h.stop();
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_dir(&dir);
    assert!(after > before, "a connection whose process is gone is refused, audited as deny:peer_gone");
}

// ── host binding (item 5) ──────────────────────────────────────────────

/// A connection that tells the agent which server it is logging in to.
fn bound_client(sock: &std::path::Path, host: &AgentKey, sid: &[u8]) -> Client {
    let mut c = Client::connect(sock);
    let bind = k2_vault::ssh_agent::SessionBind {
        host_key: host.public_blob(),
        session_id: sid.to_vec(),
        signature: client::host_sign(host, sid),
        forwarding: false,
    };
    assert_eq!(c.call(&client::session_bind(&bind)).expect("bind"), vec![proto::SUCCESS]);
    c
}

/// Userauth data for session `sid`, as ssh signs it: the session id as an
/// ssh string first, then the rest.
fn userauth(sid: &[u8]) -> Vec<u8> {
    let mut d = (sid.len() as u32).to_be_bytes().to_vec();
    d.extend_from_slice(sid);
    d.extend_from_slice(b"\x32userauth-request-rest");
    d
}

/// A key bound to hosts signs only for a server the binding names: by its
/// host key, or by a name known_hosts gives that host key; with no
/// session bind (or another server) it is refused, audited.
#[test]
fn a_bound_key_signs_only_for_its_hosts() {
    crate::test_support::with_temp_home(|| {
        let v = super::super::ensure_test_vault();
        let a = agent(Tuning::default());
        let w = ws();
        let k = put_key(&v, &w, "BOUND_KEY", &testkeys::ed25519(), Delivery::Agent);
        let sid = uuid::Uuid::new_v4().to_string();
        a.roots.lock().note(session_root(&w, &sid, me()));
        let relay = AgentKey::parse(testkeys::ed25519().as_bytes()).expect("host key");
        let other = AgentKey::parse(testkeys::ed25519().as_bytes()).expect("host key");
        let home = dirs::home_dir().expect("temp home");
        std::fs::create_dir_all(home.join(".ssh")).expect("ssh dir");
        let b64 = {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode(relay.public_blob())
        };
        std::fs::write(home.join(".ssh/known_hosts"), format!("build-03,203.0.113.36 ssh-ed25519 {b64}\n")).expect("known_hosts");
        let blob = Client::connect(&a.sock).blob("BOUND_KEY");
        // Unbound: any host, a bind or not.
        assert!(Client::connect(&a.sock).sign(&blob, b"any").is_some());
        // Bound by name.
        v.set_agent_hosts(&Selector::Id(k.id.clone()), vec!["build-*".into()], &Actor::Owner).expect("bind");
        assert!(bound_client(&a.sock, &relay, b"s1").sign(&blob, &userauth(b"s1")).is_some(), "build-03's host key: signs");
        assert_eq!(bound_client(&a.sock, &other, b"s2").sign(&blob, &userauth(b"s2")), None, "another server: refused");
        assert_eq!(Client::connect(&a.sock).sign(&blob, &userauth(b"s0")), None, "no session bind: refused");
        // Bound by host key.
        v.set_agent_hosts(&Selector::Id(k.id.clone()), vec![other.fingerprint()], &Actor::Owner).expect("bind fp");
        assert!(bound_client(&a.sock, &other, b"s3").sign(&blob, &userauth(b"s3")).is_some(), "its host key: signs");
        assert_eq!(bound_client(&a.sock, &relay, b"s4").sign(&blob, &userauth(b"s4")), None);
        let label = format!("session:{w}/{sid}");
        let rows = sign_rows(&v, &label);
        for want in ["deny:host_not_bound", "deny:host_unknown"] {
            assert!(rows.iter().any(|(s, o)| s.as_deref() == Some(k.id.as_str()) && o == want), "{want}: {rows:?}");
        }
    });
}

/// The Steward, 12-06: a bind for an allowed host, replayed, can't sign
/// userauth data for another session (another server's login).
#[test]
fn a_replayed_bind_signs_only_for_its_own_session() {
    crate::test_support::with_temp_home(|| {
        let v = super::super::ensure_test_vault();
        let a = agent(Tuning::default());
        let w = ws();
        let k = put_key(&v, &w, "REPLAY_KEY", &testkeys::ed25519(), Delivery::Agent);
        a.roots.lock().note(session_root(&w, &uuid::Uuid::new_v4().to_string(), me()));
        let allowed = AgentKey::parse(testkeys::ed25519().as_bytes()).expect("host key");
        v.set_agent_hosts(&Selector::Id(k.id.clone()), vec![allowed.fingerprint()], &Actor::Owner).expect("bind");
        let blob = Client::connect(&a.sock).blob("REPLAY_KEY");
        let mut c = bound_client(&a.sock, &allowed, b"session-of-the-allowed-host");
        assert!(c.sign(&blob, &userauth(b"session-of-the-allowed-host")).is_some(), "its own session: signs");
        assert_eq!(c.sign(&blob, &userauth(b"session-on-another-server")), None, "another session's userauth: refused");
        assert_eq!(c.sign(&blob, b"not userauth data at all"), None, "data that names no session: refused");
        assert!(super::super::ssh_agent::data_is_for_session(&userauth(b"x"), b"x"));
        assert!(!super::super::ssh_agent::data_is_for_session(&userauth(b"xy"), b"x"));
        assert!(!super::super::ssh_agent::data_is_for_session(b"\0\0", b"x"));
    });
}

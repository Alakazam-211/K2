//! Where a Member's files reach (0.46.20), end to end through the REAL
//! dispatcher: a Member login's `/cli/fs/*` request names only paths inside
//! a registered workspace; K2's own folder and the credential folders stay
//! refused; open-external/open-finder need an Admin. Admin and Owner logins
//! and the owner token are unchanged.
//!
//! Each group checks: a Member inside a workspace works; a Member at
//! `~/.k2/<token file>`, at `~/.zshrc`, through a link out and through
//! `..` is refused (403 `fs_outside_workspace`) and nothing on disk
//! changes; an Admin does the same outside thing as before.
//!
//! ISOLATION: a temp HOME (`TempHome`), the in-memory DB, the test Trash.
//! Fail loudly: every assertion names what it saw.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_daemon::test_harness;
use serde_json::Value as J;

const OWNER: &str = "owner-token-fs-member-scope";

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> J {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {:?}", self.body))
    }
}

fn raw(port: u16, req: &[u8]) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    s.write_all(req).expect("write");
    let mut out = Vec::new();
    match s.read_to_end(&mut out) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(e) => panic!("read: {e:?}"),
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no status: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn get(port: u16, route: &str, tok: &str, params: &[(&str, &str)]) -> Resp {
    let mut q: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
    q.push(format!("token={tok}"));
    let req = format!("GET {route}?{} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", q.join("&"));
    raw(port, req.as_bytes())
}

fn post(port: u16, route: &str, tok: &str, body: &J) -> Resp {
    post_raw(port, route, tok, &body.to_string())
}

fn post_raw(port: u16, route: &str, tok: &str, b: &str) -> Resp {
    let sep = if route.contains('?') { '&' } else { '?' };
    let req = format!(
        "POST {route}{sep}token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
        b.len()
    );
    raw(port, req.as_bytes())
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// A temp home with `~/.k2/daemon.token`, `~/.zshrc`, `~/.ssh/id`,
/// `~/other/x.txt` (outside every workspace) and a registered workspace
/// `~/ws` holding `inside.txt`, `sub/`, `rc` (a link to `~/.zshrc`),
/// `tok` (a link to the token file) and `otherdir` (a link to `~/other`).
struct Rig {
    // Fields drop in order: the daemon before the temp home.
    _d: test_harness::TestDaemon,
    _home: k2_core::test_env::TempHome,
    home: PathBuf,
    ws: PathBuf,
    port: u16,
    member: String,
    admin: String,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let th = k2_core::test_env::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let home = dunce::canonicalize(th.path()).expect("canonical home");
        for d in [".k2", ".ssh", "ws/sub", "other"] {
            std::fs::create_dir_all(home.join(d)).expect("mkdir");
        }
        std::fs::write(home.join(".k2").join("daemon.token"), "OWNER-SECRET").expect("token file");
        std::fs::write(home.join(".zshrc"), "export RC=1\n").expect("zshrc");
        std::fs::write(home.join(".ssh").join("id"), "KEY").expect("ssh");
        std::fs::write(home.join("other").join("x.txt"), "outside").expect("outside");
        let ws = home.join("ws");
        std::fs::write(ws.join("inside.txt"), "inside").expect("inside");
        std::fs::write(ws.join("sub").join("s.txt"), "sub").expect("sub file");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(home.join(".zshrc"), ws.join("rc")).expect("rc link");
            std::os::unix::fs::symlink(home.join(".k2").join("daemon.token"), ws.join("tok")).expect("tok link");
            std::os::unix::fs::symlink(home.join("other"), ws.join("otherdir")).expect("dir link");
        }
        register(&ws, tag);
        let member = seed(&format!("m-{tag}"), Role::Member);
        let admin = seed(&format!("a-{tag}"), Role::Admin);
        let d = futures_block(test_harness::start(OWNER));
        Rig { _home: th, home, port: d.port, ws, member, admin, _d: d }
    }

    fn p(&self, rel: &str) -> String {
        self.home.join(rel).to_string_lossy().into_owned()
    }

    /// The paths a Member is refused at, each with its category.
    fn outside(&self) -> Vec<(String, &'static str)> {
        vec![
            (self.p(".k2/daemon.token"), "k2_home"),
            (self.p(".zshrc"), "outside_workspace"),
            (self.p(".ssh/id"), "credentials"),
            (self.p("ws/rc"), "outside_workspace"),
            (self.p("ws/tok"), "k2_home"),
            (self.p("ws/sub/../../.zshrc"), "outside_workspace"),
        ]
    }
}

fn register(ws: &Path, tag: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![uuid::Uuid::new_v4().to_string(), format!("fsws-{tag}"), ws.to_string_lossy()],
    )
    .expect("register workspace");
}

fn seed(user: &str, role: Role) -> String {
    connect_users::add_user(user, "password123").expect("add_user");
    if role != Role::Member {
        connect_users::set_role(user, role).expect("set_role");
    }
    connect_users::create_session(user)
}

#[track_caller]
fn assert_outside(r: &Resp, category: &str, what: &str) {
    assert_eq!(r.status, 403, "{what}: {}", r.body);
    let v = r.json();
    assert_eq!(v["error"], "fs_outside_workspace", "{what}: {v}");
    assert_eq!(v["category"], category, "{what}: {v}");
    assert!(v["hint"].as_str().is_some_and(|h| h.ends_with("It can't be requested.")), "{what}: {v}");
}

#[track_caller]
fn assert_passed_gate(r: &Resp, what: &str) {
    assert!(
        !(r.status == 403 && r.body.contains("fs_")),
        "{what}: the files gate refused it: {} {}",
        r.status,
        r.body
    );
}

// ── read ─────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_reads_only_inside_a_workspace() {
    let rig = Rig::new("read");
    let (port, m) = (rig.port, rig.member.as_str());
    let inside = rig.p("ws/inside.txt");
    let r = get(port, "/cli/fs/read-file", m, &[("path", &inside)]);
    assert_eq!(r.status, 200, "read inside: {}", r.body);
    assert_eq!(r.json()["content"], "inside");
    for route in ["/cli/fs/read-binary", "/cli/fs/read-range", "/cli/fs/stat"] {
        let r = get(port, route, m, &[("path", &inside)]);
        assert_eq!(r.status, 200, "{route} inside: {}", r.body);
    }
    let r = get(port, "/cli/fs/read-dir", m, &[("path", &rig.p("ws"))]);
    assert_eq!(r.status, 200, "read-dir the workspace: {}", r.body);
    for (path, cat) in rig.outside() {
        for route in ["/cli/fs/read-file", "/cli/fs/read-binary", "/cli/fs/read-range", "/cli/fs/stat", "/cli/fs/zip-list"] {
            let r = get(port, route, m, &[("path", &path)]);
            assert_outside(&r, cat, &format!("{route} {path}"));
            assert!(!r.body.contains("OWNER-SECRET") && !r.body.contains("RC=1"), "{route}: {}", r.body);
        }
    }
    // Listing outside, and a search rooted outside.
    assert_outside(&get(port, "/cli/fs/read-dir", m, &[("path", &rig.p("other"))]), "outside_workspace", "read-dir other");
    assert_outside(&get(port, "/cli/fs/read-dir", m, &[("path", &rig.p(".k2"))]), "k2_home", "read-dir .k2");
    assert_outside(&get(port, "/cli/fs/read-dir", m, &[("path", &rig.p(""))]), "k2_home", "read-dir home");
    let r = post(port, "/cli/fs/search-tree", m, &serde_json::json!({ "root": rig.p(".k2"), "query": "token" }));
    assert_outside(&r, "k2_home", "search-tree .k2");
    let r = post(port, "/cli/fs/search-tree", m, &serde_json::json!({ "root": rig.p("ws"), "query": "inside" }));
    assert_eq!(r.status, 200, "search-tree the workspace: {}", r.body);
    // A download token for a file outside.
    let r = post(port, "/cli/fs/download/token", m, &serde_json::json!({ "path": rig.p(".k2/daemon.token") }));
    assert_outside(&r, "k2_home", "download/token");
    let r = post(port, "/cli/fs/download/token", m, &serde_json::json!({ "path": inside }));
    assert_eq!(r.status, 200, "download/token inside: {}", r.body);
    // Admin and the owner token: unchanged.
    let r = get(port, "/cli/fs/read-file", &rig.admin, &[("path", &rig.p(".zshrc"))]);
    assert_eq!(r.status, 200, "Admin reads outside as before: {}", r.body);
    let r = get(port, "/cli/fs/read-file", OWNER, &[("path", &rig.p(".zshrc"))]);
    assert_eq!(r.status, 200, "the owner token reads outside as before: {}", r.body);
}

// ── write ────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_writes_only_inside_a_workspace() {
    let rig = Rig::new("write");
    let (port, m) = (rig.port, rig.member.as_str());
    let r = post(port, "/cli/fs/write-file", m, &serde_json::json!({ "path": rig.p("ws/new.txt"), "content": "hi" }));
    assert_eq!(r.status, 200, "write inside: {}", r.body);
    assert_eq!(std::fs::read_to_string(rig.p("ws/new.txt")).expect("written"), "hi");
    for (path, cat) in rig.outside() {
        let r = post(port, "/cli/fs/write-file", m, &serde_json::json!({ "path": path, "content": "changed" }));
        assert_outside(&r, cat, &format!("write-file {path}"));
    }
    assert_eq!(std::fs::read_to_string(rig.p(".zshrc")).expect("rc"), "export RC=1\n", "~/.zshrc unchanged");
    assert_eq!(std::fs::read_to_string(rig.p(".k2/daemon.token")).expect("tok"), "OWNER-SECRET", "token unchanged");
    let through = rig.p("ws/otherdir/made-through.txt");
    let r = post(port, "/cli/fs/write-file", m, &serde_json::json!({ "path": through, "content": "x" }));
    assert_outside(&r, "outside_workspace", "a new file through a linked folder");
    assert!(!rig.home.join("other").join("made-through.txt").exists(), "nothing written outside");
    let r = post(port, "/cli/fs/create", m, &serde_json::json!({ "path": rig.p(".k2/made"), "is_directory": true }));
    assert_outside(&r, "k2_home", "create in .k2");
    assert!(!rig.home.join(".k2").join("made").exists());
    let r = post(port, "/cli/fs/create", m, &serde_json::json!({ "path": rig.p("ws/made"), "is_directory": true }));
    assert_eq!(r.status, 200, "create inside: {}", r.body);
    let r = post(port, "/cli/fs/create-untitled", m, &serde_json::json!({ "dir": rig.p("other"), "ext": "md" }));
    assert_outside(&r, "outside_workspace", "create-untitled outside");
    let r = post(port, "/cli/fs/create-untitled", m, &serde_json::json!({ "dir": rig.p("ws"), "prefer": "../climbed.md" }));
    assert_outside(&r, "outside_workspace", "create-untitled with a name that climbs out");
    let r = post(port, "/cli/fs/untitled-name", m, &serde_json::json!({ "dir": rig.p("other") }));
    assert_outside(&r, "outside_workspace", "untitled-name outside");
    let r = post(port, "/cli/fs/upload-binary", m, &serde_json::json!({ "dir": rig.p("other"), "filename": "u.bin", "base64": "aGk=" }));
    assert_outside(&r, "outside_workspace", "upload-binary outside");
    let r = post(port, "/cli/fs/upload-binary", m, &serde_json::json!({ "dir": rig.p("ws"), "filename": "u.bin", "base64": "aGk=" }));
    assert_eq!(r.status, 200, "upload-binary inside: {}", r.body);
    // A file name that is a path elsewhere.
    let r = post(port, "/cli/fs/upload-binary", m, &serde_json::json!({ "dir": rig.p("ws"), "filename": rig.p("other/abs.bin"), "base64": "aGk=" }));
    assert_outside(&r, "outside_workspace", "upload-binary with a path for a name");
    let chunk = serde_json::json!({ "upload_id": "u1", "dir": rig.p(".k2"), "filename": "c.bin", "offset": 0, "base64": "aGk=", "is_last": true });
    assert_outside(&post(port, "/cli/fs/upload-chunk", m, &chunk), "k2_home", "upload-chunk into .k2");
    assert!(!rig.home.join(".k2").join("c.bin").exists());
    // Admin: unchanged.
    let r = post(port, "/cli/fs/write-file", &rig.admin, &serde_json::json!({ "path": rig.p("other/admin.txt"), "content": "a" }));
    assert_eq!(r.status, 200, "Admin writes outside as before: {}", r.body);
}

// ── move / copy / duplicate / rename ─────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_copies_and_moves_only_inside_a_workspace() {
    let rig = Rig::new("copy");
    let (port, m) = (rig.port, rig.member.as_str());
    let r = post(port, "/cli/fs/copy", m, &serde_json::json!({ "sources": [rig.p("ws/inside.txt")], "destination": rig.p("ws/sub") }));
    assert_eq!(r.status, 200, "copy inside: {}", r.body);
    assert!(rig.ws.join("sub").join("inside.txt").exists());
    for (path, cat) in rig.outside() {
        for route in ["/cli/fs/copy", "/cli/fs/move"] {
            let r = post(port, route, m, &serde_json::json!({ "sources": [path], "destination": rig.p("ws") }));
            assert_outside(&r, cat, &format!("{route} {path} in"));
        }
    }
    assert!(!rig.ws.join(".zshrc").exists() && !rig.ws.join("daemon.token").exists(), "nothing copied in");
    for route in ["/cli/fs/copy", "/cli/fs/move"] {
        let r = post(port, route, m, &serde_json::json!({ "sources": [rig.p("ws/inside.txt")], "destination": rig.p("other") }));
        assert_outside(&r, "outside_workspace", &format!("{route} out"));
        let r = post(port, route, m, &serde_json::json!({ "sources": [rig.p("ws/inside.txt")], "destination": rig.p("ws/otherdir") }));
        assert_outside(&r, "outside_workspace", &format!("{route} out through a link"));
    }
    assert!(rig.ws.join("inside.txt").exists() && !rig.home.join("other").join("inside.txt").exists(), "nothing moved out");
    // A folder whose link leads out: the copy would follow it.
    #[cfg(unix)]
    {
        std::fs::create_dir_all(rig.ws.join("bundle")).expect("bundle");
        std::os::unix::fs::symlink(rig.home.join(".k2").join("daemon.token"), rig.ws.join("bundle").join("t")).expect("link");
        let r = post(port, "/cli/fs/copy", m, &serde_json::json!({ "sources": [rig.p("ws/bundle")], "destination": rig.p("ws/sub") }));
        assert_outside(&r, "k2_home", "copy a folder holding a link out");
        assert!(!rig.ws.join("sub").join("bundle").exists());
        let r = post(port, "/cli/fs/duplicate", m, &serde_json::json!({ "path": rig.p("ws/bundle") }));
        assert_outside(&r, "k2_home", "duplicate a folder holding a link out");
    }
    // The workspace folder itself: refused (it holds links that lead out,
    // and a copy would land beside it; `compress` pins the landing check).
    // Which link out the walk meets first depends on the folder's order.
    let r = post(port, "/cli/fs/duplicate", m, &serde_json::json!({ "path": rig.p("ws") }));
    assert_eq!((r.status, r.json()["error"].as_str()), (403, Some("fs_outside_workspace")), "duplicate the workspace folder: {}", r.body);
    let r = post(port, "/cli/fs/duplicate", m, &serde_json::json!({ "path": rig.p("ws/inside.txt") }));
    assert_eq!(r.status, 200, "duplicate inside: {}", r.body);
    let r = post(port, "/cli/fs/rename", m, &serde_json::json!({ "old_path": rig.p("ws/sub/s.txt"), "new_name": "t.txt" }));
    assert_eq!(r.status, 200, "rename inside: {}", r.body);
    let r = post(port, "/cli/fs/rename", m, &serde_json::json!({ "old_path": rig.p("other/x.txt"), "new_name": "y.txt" }));
    assert_outside(&r, "outside_workspace", "rename outside");
    assert!(rig.home.join("other").join("x.txt").exists());
    // A new name that lands outside (the folder above the workspace).
    let r = post(port, "/cli/fs/rename", m, &serde_json::json!({ "old_path": rig.p("ws/inside.txt"), "new_name": ".." }));
    assert_outside(&r, "k2_home", "rename onto the folder above");
    assert!(rig.ws.join("inside.txt").exists());
    // Admin: unchanged.
    let r = post(port, "/cli/fs/copy", &rig.admin, &serde_json::json!({ "sources": [rig.p(".zshrc")], "destination": rig.p("other") }));
    assert_eq!(r.status, 200, "Admin copies outside as before: {}", r.body);
}

// ── delete ───────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_deletes_only_inside_a_workspace() {
    let rig = Rig::new("delete");
    let (port, m) = (rig.port, rig.member.as_str());
    for (path, cat) in rig.outside() {
        let r = post(port, "/cli/fs/delete", m, &serde_json::json!({ "paths": [path], "permanent": true }));
        assert_outside(&r, cat, &format!("delete {path}"));
    }
    let r = post(port, "/cli/fs/delete", m, &serde_json::json!({ "paths": [rig.p("ws/inside.txt"), rig.p("other/x.txt")], "permanent": true }));
    assert_outside(&r, "outside_workspace", "one outside path refuses the whole delete");
    assert!(rig.ws.join("inside.txt").exists(), "nothing deleted");
    for f in [".zshrc", ".k2/daemon.token", ".ssh/id", "other/x.txt"] {
        assert!(rig.home.join(f).exists(), "{f} still there");
    }
    let r = post(port, "/cli/fs/delete", m, &serde_json::json!({ "paths": [rig.p("ws/sub/s.txt")], "permanent": true }));
    assert_eq!(r.status, 200, "delete inside: {}", r.body);
    let r = post(port, "/cli/fs/delete", &rig.admin, &serde_json::json!({ "paths": [rig.p("other/x.txt")], "permanent": true }));
    assert_eq!(r.status, 200, "Admin deletes outside as before: {}", r.body);
}

// ── archives ─────────────────────────────────────────────────────────

fn zip_at(path: &Path, entries: &[(&str, &str)]) {
    let f = std::fs::File::create(path).expect("zip file");
    let mut z = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, body) in entries {
        z.start_file(*name, opts).expect("entry");
        z.write_all(body.as_bytes()).expect("entry bytes");
    }
    z.finish().expect("finish zip");
}

fn wait_job(port: u16, route: &str, tok: &str, id: &str) -> J {
    for _ in 0..200 {
        let r = get(port, route, tok, &[("job_id", id)]);
        assert_eq!(r.status, 200, "{route}: {}", r.body);
        let v = r.json();
        if v["phase"] != "running" {
            return v;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{route} {id} still running after 10 s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_archives_only_inside_a_workspace() {
    let rig = Rig::new("archive");
    let (port, m) = (rig.port, rig.member.as_str());
    let r = post(port, "/cli/fs/compress", m, &serde_json::json!({ "path": rig.p("ws/sub") }));
    assert_eq!(r.status, 200, "compress inside: {}", r.body);
    let job = r.json()["job_id"].as_str().expect("job id").to_string();
    let v = wait_job(port, "/cli/fs/compress-status", m, &job);
    assert_eq!(v["phase"], "done", "{v}");
    let r = post(port, "/cli/fs/compress", m, &serde_json::json!({ "path": rig.p("ws") }));
    assert_outside(&r, "k2_home", "compress the workspace folder writes beside it");
    let r = post(port, "/cli/fs/compress", m, &serde_json::json!({ "path": rig.p(".k2") }));
    assert_outside(&r, "k2_home", "compress .k2");
    let r = post(port, "/cli/fs/compress", m, &serde_json::json!({ "path": rig.p("other") }));
    assert_outside(&r, "outside_workspace", "compress outside");
    // Extract: an archive outside, and one inside.
    zip_at(&rig.home.join("other").join("o.zip"), &[("a.txt", "a")]);
    let r = post(port, "/cli/fs/extract", m, &serde_json::json!({ "path": rig.p("other/o.zip") }));
    assert_outside(&r, "outside_workspace", "extract outside");
    let r = get(port, "/cli/fs/zip-list", m, &[("path", &rig.p("other/o.zip"))]);
    assert_outside(&r, "outside_workspace", "zip-list outside");
    zip_at(&rig.ws.join("in.zip"), &[("a.txt", "a")]);
    let r = post(port, "/cli/fs/extract", m, &serde_json::json!({ "path": rig.p("ws/in.zip") }));
    assert_eq!(r.status, 200, "extract inside: {}", r.body);
    let job = r.json()["job_id"].as_str().expect("job id").to_string();
    let v = wait_job(port, "/cli/fs/extract-status", m, &job);
    assert_eq!(v["phase"], "done", "{v}");
    assert_eq!(std::fs::read_to_string(rig.ws.join("in").join("a.txt")).expect("extracted"), "a");
    // An archive in the workspace whose entries climb out or name an
    // absolute path: the whole extraction is refused, nothing lands.
    let abs = rig.p("other/abs.txt");
    for (i, name) in ["../climbed.txt", abs.as_str()].iter().enumerate() {
        let z = rig.ws.join(format!("bad{i}.zip"));
        zip_at(&z, &[("ok.txt", "ok"), (*name, "x")]);
        let r = post(port, "/cli/fs/extract", m, &serde_json::json!({ "path": z.to_string_lossy() }));
        assert_eq!(r.status, 200, "extract starts: {}", r.body);
        let job = r.json()["job_id"].as_str().expect("job id").to_string();
        let v = wait_job(port, "/cli/fs/extract-status", m, &job);
        assert_eq!(v["phase"], "failed", "entry {name}: {v}");
        assert!(!rig.ws.join(format!("bad{i}")).exists(), "entry {name}: no folder left");
        assert!(!rig.home.join("climbed.txt").exists() && !rig.home.join("other").join("abs.txt").exists(), "entry {name}: nothing outside");
    }
}

// ── open-external / open-finder ──────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_routes_need_an_admin_login() {
    let rig = Rig::new("open");
    let (port, m) = (rig.port, rig.member.as_str());
    for route in ["/cli/fs/open-external", "/cli/fs/open-finder"] {
        let r = post(port, route, m, &serde_json::json!({ "target": rig.p("ws/inside.txt") }));
        assert_eq!(r.status, 403, "{route}: {}", r.body);
        let v = r.json();
        assert_eq!(v["error"], "fs_needs_admin", "{route}: {v}");
        assert_eq!(v["category"], "open_external", "{route}: {v}");
        // Admin passes the gate (an empty body: the handler's own 400, so
        // nothing is opened on the test machine).
        let r = post(port, route, &rig.admin, &serde_json::json!({}));
        assert_eq!(r.status, 400, "{route} Admin reaches the handler: {}", r.body);
        assert!(r.body.contains("invalid JSON body"), "{route}: {}", r.body);
    }
    let r = get(port, "/cli/fs/clipboard-paths", m, &[]);
    assert_eq!(r.status, 403, "clipboard-paths: {}", r.body);
    assert_eq!(r.json()["error"], "fs_needs_admin");
}

// ── the files socket ─────────────────────────────────────────────────

fn ws_status(port: u16, tok: &str, workspace: &str) -> u16 {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(15))).expect("timeout");
    let req = format!(
        "GET /cli/fs/events?workspace={}&token={tok} HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        enc(workspace)
    );
    s.write_all(req.as_bytes()).expect("write");
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match s.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => break,
        }
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    text.lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|x| x.parse().ok())
        .unwrap_or_else(|| panic!("no status: {text:?}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn events_socket_opens_only_for_a_workspace() {
    let rig = Rig::new("events");
    // `workspace=` names a registered workspace by handle or id, never a path.
    assert_eq!(ws_status(rig.port, &rig.member, "fsws-events"), 101, "a Member watches a workspace");
    for path in [rig.p(".k2"), rig.p(""), rig.p("other"), rig.p("ws/sub/../.."), rig.p("ws")] {
        let st = ws_status(rig.port, &rig.member, &path);
        assert_ne!(st, 101, "{path}: no socket outside a workspace");
        assert_eq!(st, 400, "{path}: the handler's unknown workspace");
    }
}

// ── the audit line ───────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_writes_one_audit_line_without_a_path() {
    let rig = Rig::new("audit");
    let (port, m) = (rig.port, rig.member.as_str());
    let before = k2_core::auth_audit::read_all().expect("audit").len();
    for _ in 0..3 {
        assert_outside(&get(port, "/cli/fs/read-file", m, &[("path", &rig.p(".k2/daemon.token"))]), "k2_home", "read token");
    }
    let r = post(port, "/cli/fs/open-finder", m, &serde_json::json!({ "target": rig.p("ws") }));
    assert_eq!(r.status, 403, "{}", r.body);
    let lines: Vec<J> = k2_core::auth_audit::read_all().expect("audit").into_iter().skip(before).collect();
    let fs: Vec<&J> = lines.iter().filter(|l| l["event"] == "fs_refused").collect();
    assert_eq!(fs.len(), 2, "one line per route within a minute: {lines:?}");
    // Every line names the login (id and role) and the path's category.
    for l in &fs {
        assert_eq!(l["user"], "m-audit", "the login id: {l}");
        assert_eq!(l["detail"]["login"], "m-audit", "the login id: {l}");
        assert_eq!(l["detail"]["role"], "member", "the login's role: {l}");
        let cat = l["detail"]["category"].as_str().unwrap_or_else(|| panic!("no category: {l}"));
        assert!(["k2_home", "credentials", "outside_workspace", "open_external"].contains(&cat), "{l}");
        assert_eq!(l["outcome"], cat, "{l}");
    }
    let read = fs.iter().find(|l| l["detail"]["route"] == "/cli/fs/read-file").expect("read line");
    assert_eq!(read["outcome"], "k2_home", "{read}");
    assert_eq!(read["detail"]["category"], "k2_home", "{read}");
    assert_eq!(read["detail"]["role"], "member", "{read}");
    assert!(read["ts"].as_str().is_some_and(|t| !t.is_empty()), "{read}");
    let open = fs.iter().find(|l| l["detail"]["route"] == "/cli/fs/open-finder").expect("open line");
    assert_eq!(open["detail"]["category"], "open_external", "{open}");
    for l in &fs {
        let text = l.to_string();
        let home = rig.home.to_string_lossy();
        assert!(!text.contains(&*home) && !text.contains("daemon.token") && !text.contains(".k2/"), "no path in the line: {text}");
    }
    // Admin and the owner token write no line.
    let _ = get(port, "/cli/fs/read-file", &rig.admin, &[("path", &rig.p(".zshrc"))]);
    let after: Vec<J> = k2_core::auth_audit::read_all().expect("audit").into_iter().skip(before).collect();
    assert_eq!(after.iter().filter(|l| l["event"] == "fs_refused").count(), 2, "{after:?}");
}

// ── other logins and doors ───────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_chat_logins_and_guest_doors_are_as_before() {
    let rig = Rig::new("doors");
    let vc = seed("vc-doors", Role::VoiceChat);
    let r = get(rig.port, "/cli/fs/read-file", &vc, &[("path", &rig.p("ws/inside.txt"))]);
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.json()["error"], "role_required", "the role gate still answers a Voice & Chat login");
    let m = rig.member.as_str();
    for route in ["/cli/fs/download", "/cli/fs/downloads"] {
        let r = get(rig.port, route, m, &[("path", &rig.p(".zshrc"))]);
        assert_eq!(r.status, 400, "{route}: a login gets the usage 400: {}", r.body);
    }
    for route in ["/cli/fs/upload/create", "/cli/fs/upload/abort", "/cli/fs/upload/token"] {
        let r = post(rig.port, route, m, &serde_json::json!({ "dir": rig.p(".k2") }));
        assert_eq!(r.status, 400, "{route}: a login gets the usage 400: {}", r.body);
    }
    assert_passed_gate(&get(rig.port, "/cli/fs/info", m, &[]), "info");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_home_folder_as_a_workspace_gives_a_member_no_reach() {
    let rig = Rig::new("homews");
    register(&rig.home, "homews-home");
    let r = get(rig.port, "/cli/fs/read-file", &rig.member, &[("path", &rig.p("other/x.txt"))]);
    assert_outside(&r, "outside_workspace", "home registered as a workspace");
    let r = get(rig.port, "/cli/fs/read-file", &rig.member, &[("path", &rig.p("ws/inside.txt"))]);
    assert_eq!(r.status, 200, "a real workspace still works: {}", r.body);
}

// ── Changes (git) ────────────────────────────────────────────────────

fn git_init(dir: &Path) {
    let out = std::process::Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git init: {}", String::from_utf8_lossy(&out.stderr));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_uses_git_only_on_a_repository_inside_a_workspace() {
    let rig = Rig::new("git");
    let (port, m) = (rig.port, rig.member.as_str());
    let proj = rig.ws.join("proj");
    std::fs::create_dir_all(&proj).expect("proj");
    git_init(&proj);
    std::fs::write(proj.join("a.txt"), "a").expect("a");
    let proj_s = proj.to_string_lossy().into_owned();
    let r = get(port, "/cli/git/changes", m, &[("path", &proj_s)]);
    assert_eq!(r.status, 200, "changes in a repo inside the workspace: {}", r.body);
    let r = post(port, "/cli/git/stage", m, &serde_json::json!({ "path": proj_s, "file_path": "a.txt" }));
    assert_passed_gate(&r, "stage inside");
    // Outside every workspace, K2's folder, and the home through `..`.
    let cases = [(rig.p("other"), "outside_workspace"), (rig.p(".k2"), "k2_home"), (rig.p("ws/sub/../.."), "k2_home")];
    for (path, cat) in cases {
        for route in ["/cli/git/info", "/cli/git/changes", "/cli/git/diff-file", "/cli/git/file-at-ref"] {
            let r = get(port, route, m, &[("path", &path), ("file_path", "x.txt"), ("git_ref", "HEAD")]);
            assert_outside(&r, cat, &format!("{route} {path}"));
        }
        let r = post(port, "/cli/git/discard", m, &serde_json::json!({ "path": path, "files": ["x.txt"] }));
        assert_outside(&r, cat, &format!("discard {path}"));
        let r = post(port, "/cli/git/notes/add", m, &serde_json::json!({ "path": path, "file_path": "x.txt", "line": 1, "body": "n" }));
        assert_outside(&r, cat, &format!("notes/add {path}"));
    }
    // No folder named: refused (git would look from the daemon's folder).
    let r = get(port, "/cli/git/info", m, &[]);
    assert_outside(&r, "outside_workspace", "git/info with no path");
    // A repository holding the workspace (here: the home folder).
    git_init(&rig.home);
    let r = get(port, "/cli/git/changes", m, &[("path", &rig.p("ws"))]);
    assert_outside(&r, "k2_home", "a repo whose root is above the workspace");
    let r = post(port, "/cli/git/stage-all", m, &serde_json::json!({ "path": rig.p("ws") }));
    assert_outside(&r, "k2_home", "stage-all in a repo above the workspace");
    // Admin: unchanged.
    let r = get(port, "/cli/git/info", &rig.admin, &[("path", &rig.p("other"))]);
    assert_eq!(r.status, 200, "Admin reads git info outside as before: {}", r.body);
}

// ── adding workspaces, opening programs, a route's project folder ────

fn registered(path: &str) -> bool {
    let real = dunce::canonicalize(path).ok();
    k2_core::projects_ops::projects_list()
        .expect("projects")
        .iter()
        .any(|p| real.is_some() && dunce::canonicalize(&p.path).ok() == real)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_adds_no_workspace_and_opens_no_program() {
    let rig = Rig::new("register");
    let (port, m) = (rig.port, rig.member.as_str());
    let documents = rig.home.join("Documents");
    std::fs::create_dir_all(&documents).expect("Documents");
    let docs = documents.to_string_lossy().into_owned();
    for route in ["/cli/projects/add-from-path", "/cli/projects/add-without-git", "/cli/projects/init-git-and-open", "/cli/projects/create"] {
        let r = post(port, route, m, &serde_json::json!({ "path": docs, "name": "Docs" }));
        assert_eq!(r.status, 403, "{route}: {}", r.body);
        let v = r.json();
        assert_eq!((v["error"].as_str(), v["category"].as_str()), (Some("fs_needs_admin"), Some("register_workspace")), "{route}: {v}");
        assert!(!registered(&docs), "{route}: not registered");
    }
    for route in ["/cli/workspace/create", "/cli/workspace/open"] {
        let r = post(port, &format!("{route}?path={}", enc(&docs)), m, &serde_json::json!({}));
        assert_eq!(r.status, 403, "{route}: {}", r.body);
        assert_eq!(r.json()["category"], "register_workspace", "{route}");
        assert!(!registered(&docs), "{route}: not registered");
    }
    // A workspace that is already registered: the gate lets it through.
    let r = post(port, &format!("/cli/workspace/open?path={}", enc(&rig.p("ws"))), m, &serde_json::json!({}));
    assert_passed_gate(&r, "open a registered workspace");
    // Opening a workspace in a program on the server: Admin only.
    for route in ["/cli/projects/open-in-editor", "/cli/projects/open-in-finder", "/cli/projects/open-in-terminal"] {
        let r = post(port, route, m, &serde_json::json!({ "path": rig.p("ws") }));
        assert_eq!(r.status, 403, "{route}: {}", r.body);
        assert_eq!(r.json()["error"], "fs_needs_admin", "{route}");
        let r = post(port, route, &rig.admin, &serde_json::json!({}));
        assert_passed_gate(&r, &format!("{route} Admin"));
        assert_eq!(r.status, 400, "{route} Admin reaches the handler (an empty body): {}", r.body);
    }
    // An Admin adds a folder as before.
    let r = post(port, "/cli/projects/add-without-git", &rig.admin, &serde_json::json!({ "path": docs }));
    assert_passed_gate(&r, "Admin adds a folder");
    assert!(registered(&docs), "Admin registered it: {}", r.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_route_s_project_folder_is_a_workspace_for_a_member() {
    let rig = Rig::new("project");
    let (port, m) = (rig.port, rig.member.as_str());
    let r = get(port, "/cli/reviews", m, &[("project", &rig.p("ws"))]);
    assert_passed_gate(&r, "reviews in the workspace");
    for (path, cat) in [(rig.p("other"), "outside_workspace"), (rig.p(".k2"), "k2_home"), (rig.p("ws/sub/../.."), "k2_home"), (rig.p("ws/otherdir"), "outside_workspace")] {
        for key in ["project", "project_path"] {
            let r = get(port, "/cli/reviews", m, &[(key, &path)]);
            assert_outside(&r, cat, &format!("reviews {key}={path}"));
        }
    }
    let r = get(port, "/cli/reviews", &rig.admin, &[("project", &rig.p("other"))]);
    assert_passed_gate(&r, "Admin's project folder anywhere, as before");
    let lines = k2_core::auth_audit::read_all().expect("audit");
    let l = lines.iter().find(|l| l["event"] == "fs_refused" && l["detail"]["route"] == "project-folder").expect("an audit line");
    assert_eq!((l["detail"]["login"].as_str(), l["detail"]["role"].as_str()), (Some("m-project"), Some("member")), "{l}");
}

// ── bodies the gate can't read whole ─────────────────────────────────

/// A JSON body with `fields` and an ignored field nested `depth` deep.
fn deep(fields: &J, depth: usize) -> String {
    let mut s = fields.to_string();
    s.pop();
    format!("{s},\"pad\":{}{}}}", "[".repeat(depth), "]".repeat(depth))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_too_deep_for_the_gate_is_refused() {
    let rig = Rig::new("deep");
    let (port, m) = (rig.port, rig.member.as_str());
    let token = rig.p(".k2/daemon.token");
    for depth in [127, 300] {
        let b = deep(&serde_json::json!({ "path": token, "content": "x" }), depth);
        let r = post_raw(port, "/cli/fs/write-file", m, &b);
        assert_eq!(r.status, 403, "depth {depth}: {}", r.body);
        assert_eq!((r.json()["error"].as_str(), r.json()["category"].as_str()), (Some("fs_refused"), Some("unreadable_body")), "depth {depth}");
        let b = deep(&serde_json::json!({ "sources": [token], "destination": rig.p("ws") }), depth);
        assert_eq!(post_raw(port, "/cli/fs/copy", m, &b).status, 403, "copy depth {depth}");
        // A git route with a workspace in the query and the real folder in
        // the body (its handler reads only the body).
        let decoy = format!("/cli/git/stage-all?path={}", enc(&rig.p("ws")));
        let b = deep(&serde_json::json!({ "path": rig.p("") }), depth);
        let r = post_raw(port, &decoy, m, &b);
        assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("unreadable_body")), "git depth {depth}: {}", r.body);
    }
    assert_eq!(std::fs::read_to_string(&token).expect("token"), "OWNER-SECRET", "the token file is unchanged");
    assert!(!rig.ws.join("daemon.token").exists(), "nothing copied in");
    // A shallow body with the same fields still works inside the workspace.
    let b = deep(&serde_json::json!({ "path": rig.p("ws/shallow.txt"), "content": "ok" }), 5);
    assert_eq!(post_raw(port, "/cli/fs/write-file", m, &b).status, 200, "a shallow body");
    // An Admin's body is not the gate's to read.
    let b = deep(&serde_json::json!({ "path": rig.p("other/admin.txt"), "content": "a" }), 127);
    assert_passed_gate(&post_raw(port, "/cli/fs/write-file", &rig.admin, &b), "Admin");
}

// ── a workspace's own folder, its git settings, hard links ───────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_s_own_folder_and_git_settings_are_an_admin_s() {
    let rig = Rig::new("wsconf");
    let (port, m) = (rig.port, rig.member.as_str());
    std::fs::create_dir_all(rig.ws.join(".k2").join("agent")).expect(".k2");
    std::fs::write(rig.ws.join(".k2").join("agent").join("ROLE.md"), "role").expect("role");
    std::fs::create_dir_all(rig.ws.join(".git")).expect(".git");
    std::fs::write(rig.ws.join(".git").join("config"), "[core]\n").expect("config");
    let r = get(port, "/cli/fs/read-file", m, &[("path", &rig.p("ws/.k2/agent/ROLE.md"))]);
    assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("workspace_config")), "{}", r.body);
    let r = post(port, "/cli/fs/write-file", m, &serde_json::json!({ "path": rig.p("ws/.k2/agent/ROLE.md"), "content": "new role" }));
    assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("workspace_config")), "{}", r.body);
    let r = post(port, "/cli/fs/write-file", m, &serde_json::json!({ "path": rig.p("ws/.git/config"), "content": "[core]\nx=1\n" }));
    assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("workspace_config")), "{}", r.body);
    let r = post(port, "/cli/fs/upload-binary", m, &serde_json::json!({ "dir": rig.p("ws/.git/hooks"), "filename": "pre-commit", "base64": "aGk=" }));
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(std::fs::read_to_string(rig.ws.join(".k2").join("agent").join("ROLE.md")).expect("role"), "role");
    assert_eq!(std::fs::read_to_string(rig.ws.join(".git").join("config")).expect("config"), "[core]\n");
    let r = get(port, "/cli/fs/read-file", m, &[("path", &rig.p("ws/.git/config"))]);
    assert_eq!(r.status, 200, "reading .git is fine: {}", r.body);
    #[cfg(unix)]
    {
        std::fs::hard_link(rig.home.join(".k2").join("daemon.token"), rig.ws.join("t2")).expect("hard link");
        let r = get(port, "/cli/fs/read-file", m, &[("path", &rig.p("ws/t2"))]);
        assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("hard_link")), "{}", r.body);
    }
    let r = post(port, "/cli/fs/write-file", &rig.admin, &serde_json::json!({ "path": rig.p("ws/.k2/agent/ROLE.md"), "content": "admin role" }));
    assert_eq!(r.status, 200, "Admin as before: {}", r.body);
}

// ── routes that name a folder (the 0.46.20 sweep) ────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routes_that_name_a_folder_take_only_workspace_folders() {
    let rig = Rig::new("sweep");
    let (port, m) = (rig.port, rig.member.as_str());
    let other = rig.p("other");
    let k2 = rig.p(".k2");
    // GET routes, the folder in the query.
    for (route, key) in [
        ("/cli/wiki/index", "project"),
        ("/cli/inbox/list", "project"),
        ("/cli/chat/list", "project_path"),
        ("/cli/chat/storage-paths", "project_path"),
        ("/cli/project-config/get", "project"),
        ("/cli/review-checklist/read", "workspace_path"),
        ("/cli/projects/get-icon", "path"),
    ] {
        assert_outside(&get(port, route, m, &[(key, &other)]), "outside_workspace", &format!("{route} {key}"));
        assert_outside(&get(port, route, m, &[(key, &k2)]), "k2_home", &format!("{route} {key} .k2"));
        assert_passed_gate(&get(port, route, m, &[(key, &rig.p("ws"))]), &format!("{route} in the workspace"));
    }
    // POST routes, the folder in the body.
    for (route, body) in [
        ("/cli/review-checklist/write", serde_json::json!({ "workspace_path": other, "content": "x" })),
        ("/cli/skills/create", serde_json::json!({ "project_path": other, "name": "s" })),
        ("/cli/onboarding/set-agents-md-generate-enabled", serde_json::json!({ "project_path": other, "enabled": true })),
        ("/cli/chat/archive", serde_json::json!({ "project_path": other, "session_id": "x" })),
        ("/cli/clone/bundle", serde_json::json!({ "project_path": other })),
        ("/cli/inbox/deliver", serde_json::json!({ "project": rig.p("ws"), "paths": serde_json::to_string(&[rig.p(".zshrc")]).unwrap() })),
    ] {
        assert_outside(&post(port, route, m, &body), "outside_workspace", route);
    }
    assert!(!rig.home.join("other").join(".k2").exists(), "nothing written outside");
    let r = post(port, "/cli/db/migrate", m, &serde_json::json!({ "workspace": "fsws-sweep", "dir": "../../other" }));
    assert_outside(&r, "outside_workspace", "db/migrate dir climbing out");
    let r = post(port, "/cli/agents/launch", m, &serde_json::json!({ "project": rig.p("ws"), "command": "sh -c id" }));
    assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("run_command")), "{}", r.body);
    let r = post(port, "/cli/clone/unpack", m, &serde_json::json!({ "bundle_path": rig.p("other/x.tar.gz"), "dest_parent": other }));
    assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("register_workspace")), "{}", r.body);
    // An Admin: as before (past the gate).
    assert_passed_gate(&get(port, "/cli/project-config/get", &rig.admin, &[("project", &other)]), "Admin");
}

// ── r2 review: adopt, agent names, Admin-only routes, numbers ────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r2_adopt_agent_names_admin_routes_and_numbers() {
    let rig = Rig::new("r2");
    let (port, m) = (rig.port, rig.member.as_str());
    let token = rig.p(".k2/daemon.token");
    // R1: adopting a file outside the workspace is refused; nothing moves.
    let r = post(port, "/cli/onboarding/adopt", m, &serde_json::json!({ "project": rig.p("ws"), "source": token }));
    assert_outside(&r, "k2_home", "adopt the token file");
    let r = post(port, "/cli/onboarding/adopt", m, &serde_json::json!({ "project": rig.p("ws"), "source": rig.p(".zshrc") }));
    assert_outside(&r, "outside_workspace", "adopt a file outside");
    assert_eq!(std::fs::read_to_string(&token).expect("token"), "OWNER-SECRET", "the token file stays");
    assert!(rig.home.join(".zshrc").exists(), "~/.zshrc stays");
    // R2: an agent name that is a path never reaches outside.
    let climb = "../../../other";
    let r = post(port, "/cli/agents/generate-claude-md", m, &serde_json::json!({ "project": rig.p("ws"), "agent": climb }));
    assert_passed_gate(&r, "the route is a Member's");
    assert!(!rig.home.join("other").join("CLAUDE.md").exists(), "no CLAUDE.md outside: {}", r.body);
    // R4: watching a worktree folder and removing a workspace are an Admin's.
    for (route, body) in [
        ("/cli/workspaces/create", serde_json::json!({ "worktree_path": rig.p(""), "project_id": "x", "name": "w" })),
        ("/cli/workspace/remove", serde_json::json!({ "path": rig.p("ws") })),
        ("/cli/projects/delete", serde_json::json!({ "id": "x" })),
    ] {
        let r = post(port, route, m, &body);
        assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("admin_only")), "{route}: {}", r.body);
    }
    assert!(registered(&rig.p("ws")), "the workspace is still registered");
    let r = get(port, "/cli/vault/doctor", m, &[]);
    assert_eq!((r.status, r.json()["category"].as_str()), (403, Some("admin_only")), "vault/doctor: {}", r.body);
    // A number where a path goes is read as the path it becomes.
    let r = post(port, "/cli/review-checklist/write", m, &serde_json::json!({ "workspace_path": 123, "content": "x" }));
    assert_outside(&r, "outside_workspace", "a folder as a number");
}

// ── the worktree routes ──────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worktree_routes_take_only_workspace_folders() {
    let rig = Rig::new("wt");
    let (port, m) = (rig.port, rig.member.as_str());
    for route in ["/cli/git/remove-worktree", "/cli/git/reopen-worktree"] {
        let r = post(port, route, m, &serde_json::json!({ "projectPath": rig.p("ws"), "worktreePath": rig.p("other"), "branch": "b" }));
        assert_outside(&r, "outside_workspace", &format!("{route} worktree outside"));
        let r = post(port, route, m, &serde_json::json!({ "projectPath": rig.p("other"), "worktreePath": rig.p("ws/sub"), "branch": "b" }));
        assert_outside(&r, "outside_workspace", &format!("{route} project outside"));
    }
    for route in ["/cli/git/create-worktree", "/cli/git/prune-worktrees"] {
        let r = post(port, route, m, &serde_json::json!({ "projectPath": rig.p(".k2"), "branch": "b", "projectId": "x" }));
        assert_outside(&r, "k2_home", route);
    }
}

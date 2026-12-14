//! One damaged record in the docs store never takes the other documents
//! down with it.
//!
//! The real daemon runs in a temp HOME and people's documents are edited.
//! It ends one of two ways ([`Stop`]): killed, so the next start runs the
//! kit's recovery over the whole store, or stopped as a restart stops it.
//! Then one row of one document is damaged, the daemon starts again, and for
//! each kind of row ([`KINDS`]; a new kind is one line there):
//!   - every other document opens and takes an edit, which reaches its file;
//!   - the damaged one says so in plain words, over the routes and, for a
//!     live document, on the Live socket, and its file is as it was; where
//!     the damage needn't stop it ([`Then`]) it works instead;
//!   - the daemon stays up.
//!
//! Every kind runs after both, even after one fails; the failures are
//! listed together.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use redb::{ReadableTable, TableDefinition};
use serde_json::{json, Value as J};
use tokio_tungstenite::tungstenite;

#[path = "../../../vendor/k2-mpc-psd/crates/psd/tests/support/mod.rs"]
mod psd;
#[path = "support/app_fixture.rs"]
mod app_fixture;
#[path = "docs_damaged_store/handoff.rs"]
mod handoff;
#[path = "docs_damaged_store/long_sleep.rs"]
mod long_sleep;
#[path = "docs_damaged_store/normal_stop.rs"]
mod normal_stop;

/// The kit's tables the rows are in (`store/mod.rs`, `store/blob.rs`), by
/// their names on disk.
const DOCS: TableDefinition<u64, &[u8]> = TableDefinition::new("docs");
const PATHS: TableDefinition<&str, u64> = TableDefinition::new("paths");
const SNAPSHOTS: TableDefinition<u64, &[u8]> = TableDefinition::new("snapshots");
const UPDATES: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("updates");
const SYNC: TableDefinition<(u64, u8), &[u8]> = TableDefinition::new("sync");
const BLOB_VERSIONS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("blob_versions");

const BLOB_SYNC: TableDefinition<(u64, u8), &[u8]> = TableDefinition::new("blob_sync");
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
const DOC_KEYS: TableDefinition<u64, &[u8]> = TableDefinition::new("doc_keys");
const VERSIONS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("versions");
const CHANGES: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("changes");
const REVERTS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("reverts");
const CLIENT_KINDS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("client_kinds");
const DOC_REMOVALS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("doc_removals");
const BLOB_VERB_LOGS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("blob_verb_logs");

const TEXT: &str = "paper.md";
const STORED: &str = "stored.bin";
const IMAGE: &str = "image.psd";

/// Every document in the workspace, and whether it is live text (else a
/// stored file).
const ALL: &[(&str, bool)] = &[(TEXT, true), ("notes.md", true), ("plain.txt", true), (STORED, false), ("picture.bin", false), (IMAGE, false)];

// ── Damage ───────────────────────────────────────────────────────────

/// The row at `$key` cut in half. It must be there, or the case says
/// nothing. (Macros: the tables' key types differ.)
macro_rules! cut {
    ($w:expr, $table:expr, $key:expr) => {{
        let mut t = $w.open_table($table).expect("the table");
        let row = t.get($key).expect("read").expect("the row to damage is in the store").value().to_vec();
        assert!(row.len() > 1, "a row to cut: {} bytes", row.len());
        t.insert($key, &row[..row.len() / 2]).expect("damage");
    }};
}

/// The document's last row in a table keyed `(document, number)` cut in half.
macro_rules! cut_newest {
    ($w:expr, $table:expr, $id:expr) => {{
        let last: (u64, u64) = {
            let t = $w.open_table($table).expect("the table");
            let mut rows = t.range(($id, 0)..=($id, u64::MAX)).expect("range");
            let (k, _) = rows.next_back().expect("a row to damage is in the store").expect("read");
            let last = k.value();
            last
        };
        cut!($w, $table, last)
    }};
}

/// The image's head version gets the log an agent's layer verb leaves, then
/// its version row is cut. K2 runs no verb that keeps a log yet (the PSD
/// pack's own command runner does, `k2_mpc_psd::command::run`), so the row
/// is written here, as the kit writes it (`store/verb_logs.rs`).
fn log_then_cut(w: &redb::WriteTransaction, id: u64) {
    let head: (u64, u64) = {
        let t = w.open_table(BLOB_VERSIONS).expect("the table");
        let mut rows = t.range((id, 0)..=(id, u64::MAX)).expect("range");
        let (k, _) = rows.next_back().expect("a version").expect("read");
        let head = k.value();
        head
    };
    let mut log = vec![1u8];
    log.extend(0u64.to_le_bytes());
    log.extend((head.1 - 1).to_le_bytes());
    log.extend(1u32.to_le_bytes());
    for words in [["layer", "hide", "Logo"].as_slice(), &[], &["Logo"]] {
        log.extend((words.len() as u32).to_le_bytes());
        for word in words {
            log.extend((word.len() as u32).to_le_bytes());
            log.extend(word.as_bytes());
        }
    }
    w.open_table(BLOB_VERB_LOGS).expect("the table").insert(head, log.as_slice()).expect("the log");
    cut!(w, BLOB_VERSIONS, head);
}

/// A number in the store's own table set for the document (`seq_floor.rs`).
fn set_meta(w: &redb::WriteTransaction, key: &str, to: u64) {
    w.open_table(META).expect("meta").insert(key, to).expect("set");
}

/// What the damaged document must do then.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Then {
    /// Refused, in the plain words.
    Refused,
    /// Works like any other.
    Works,
    /// Either of the two, each whole: never a half-open document.
    Either,
}
use Then::{Either, Refused, Works};

/// What is damaged: its name, the document it belongs to, what that
/// document does then, and how it is damaged.
type Kind = (&'static str, &'static str, Then, fn(&redb::WriteTransaction, u64));

const KINDS: &[Kind] = &[
    ("the document's own row", TEXT, Refused, |w, id| cut!(w, DOCS, id)),
    ("its snapshot", TEXT, Refused, |w, id| cut!(w, SNAPSHOTS, id)),
    ("one update", TEXT, Refused, |w, id| cut_newest!(w, UPDATES, id)),
    ("its sync row", TEXT, Refused, |w, id| cut!(w, SYNC, (id, 0))),
    ("a blob's head", STORED, Refused, |w, id| cut_newest!(w, BLOB_VERSIONS, id)),
    ("a blob's sync row", STORED, Refused, |w, id| cut!(w, BLOB_SYNC, (id, 0))),
    ("the version row behind a verb log", IMAGE, Refused, log_then_cut),
    ("a version floor no document can have", TEXT, Refused, |w, id| set_meta(w, &format!("seq_floor/{id:020}"), u64::MAX)),
    ("a blob's version floor no document can have", STORED, Refused, |w, id| set_meta(w, &format!("blob_floor/{id:020}"), u64::MAX)),
    ("a version floor's key from a later kit", TEXT, Works, |w, id| set_meta(w, &format!("seq_floor/{id:020}/later"), 7)),
    ("a blob's version floor's key from a later kit", STORED, Works, |w, _| set_meta(w, "blob_floor/later", 7)),
    // K2 writes no chunked versions, so it never makes this table: a store
    // that a later release wrote may hold it, and the blob store reads it.
    ("an entry in the list of removed files", STORED, Works, |w, id| {
        w.open_table(DOC_REMOVALS).expect("the table").insert((id, 1), [0xffu8; 3].as_slice()).expect("insert");
    }),
    ("its key for hashes", TEXT, Either, |w, id| cut!(w, DOC_KEYS, id)),
    ("its last version", TEXT, Either, |w, id| cut_newest!(w, VERSIONS, id)),
    ("its last change", TEXT, Either, |w, id| cut_newest!(w, CHANGES, id)),
    ("what takes its last change back", TEXT, Either, |w, id| cut_newest!(w, REVERTS, id)),
    ("a person's writer", TEXT, Either, |w, id| cut_newest!(w, CLIENT_KINDS, id)),
];

// ── Damage, done ─────────────────────────────────────────────────────

/// How the daemon ended before its store was damaged.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stop {
    /// SIGKILL: the store isn't closed, and the next open recovers it.
    Killed,
    /// SIGTERM, as a restart stops it: the store is closed cleanly.
    Normal,
}

/// The store as `stop` left it (checked: a recovery is due after a kill
/// alone), then `damage` done to `doc`'s row.
fn damage(store: &Path, stop: Stop, doc: &str, damage: fn(&redb::WriteTransaction, u64)) {
    let db = redb::Database::open(store).expect("the daemon's store");
    let w = db.begin_write().expect("write");
    {
        let open = w.open_table(META).expect("meta").get("grouped_open").expect("read").map(|v| v.value());
        assert_eq!(open == Some(1), stop == Stop::Killed, "{stop:?}: the store's open mark: {open:?}");
        let id = {
            let paths = w.open_table(PATHS).expect("paths");
            let mut ids = paths.iter().expect("iter").map(|kv| kv.expect("row")).filter(|(k, _)| k.value().ends_with(doc)).map(|(_, v)| v.value());
            let id = ids.next().unwrap_or_else(|| panic!("{doc} is in the store"));
            assert!(ids.next().is_none(), "one document named {doc}");
            id
        };
        damage(&w, id);
    }
    w.commit().expect("commit");
}

// ── The daemon ───────────────────────────────────────────────────────

struct Daemon {
    child: Child,
    port: u16,
    owner: String,
    log: PathBuf,
    _rt: k2_core::test_env::DaemonRuntime,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Where this build keeps its data in the user home `home`.
fn data_dir(home: &Path) -> PathBuf {
    k2_core::paths::k2_home_from(None, || Some(home.to_path_buf())).expect("no override is read here").expect("a user home was given")
}

impl Daemon {
    fn start(home: &Path, n: usize) -> Daemon {
        Self::start_with(home, n, &[])
    }

    /// `start`, with these variables too. No service manager's: it answers
    /// to the test alone.
    fn start_with(home: &Path, n: usize, envs: &[(&str, &str)]) -> Daemon {
        let data = data_dir(home);
        std::fs::create_dir_all(&data).expect("data dir");
        for f in ["daemon.port", "daemon.token"] {
            let _ = std::fs::remove_file(data.join(f));
        }
        let shims = home.join("agent-shim-empty");
        std::fs::create_dir_all(&shims).expect("shim dir");
        let rt = k2_core::test_env::DaemonRuntime::new(home);
        let log = home.join(format!("daemon-{n}.log"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_k2-daemon"));
        for (k, _) in std::env::vars() {
            if k.starts_with("K2_") || k.starts_with("K2SO_") {
                cmd.env_remove(k);
            }
        }
        cmd.env("HOME", home)
            .envs(rt.envs())
            .env("K2_TEST_AGENT_SHIM_DIR", &shims)
            .env("K2SO_WATCHDOG_DISABLED", "1")
            .env(k2_core::docs_store::ENV_PATH, store_path(home))
            .env_remove("INVOCATION_ID")
            .env_remove("NOTIFY_SOCKET")
            .env_remove("XPC_SERVICE_NAME")
            .envs(envs.iter().copied())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).expect("log"));
        let child = cmd.spawn().expect("spawn k2-daemon");
        let mut d = Daemon { child, port: 0, owner: String::new(), log, _rt: rt };
        let read = |f: &str| std::fs::read_to_string(data.join(f)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        d.wait("its port and token", |d| {
            let (Some(port), Some(owner)) = (read("daemon.port").and_then(|p| p.parse().ok()), read("daemon.token")) else { return false };
            (d.port, d.owner) = (port, owner);
            true
        });
        d.wait("ready", |d| d.try_http("GET", "/boot-status", None).is_some_and(|(s, j)| s == 200 && j["phase"] == "ready"));
        d
    }

    /// `ready` within 60 s, while the process lives.
    fn wait(&mut self, what: &str, mut ready: impl FnMut(&mut Daemon) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !ready(self) {
            assert!(self.alive(), "the daemon ended before {what}: {}", self.docs_log());
            assert!(Instant::now() < deadline, "the daemon: no {what} in 60 s: {}", self.docs_log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Stopped as a restart stops it: SIGTERM, then gone.
    fn stop(mut self) {
        let term = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status().expect("kill -TERM");
        assert!(term.success(), "SIGTERM sent");
        let deadline = Instant::now() + Duration::from_secs(60);
        while self.alive() {
            assert!(Instant::now() < deadline, "the daemon didn't stop in 60 s");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// SIGKILL: it closes nothing.
    fn kill(mut self) {
        assert!(self.alive(), "still running: {}", self.docs_log());
        self.child.kill().expect("kill");
        let end = self.child.wait().expect("wait");
        assert!(!end.success(), "killed, not stopped: {end}");
    }

    /// The live documents are on and their store is open.
    fn docs_up(&mut self) {
        self.wait("the docs store", |d| d.http("GET", "/cli/docs/cores", None).1["saves"]["running"] == "grouped");
    }

    /// A fresh home's setup: the workspace `papers`, and the cores on.
    fn set_up(&mut self, ws: &Path) {
        self.ok("POST", "/cli/projects/create", Some(json!({ "name": "papers", "path": ws })));
        self.ok("POST", "/cli/settings/update", Some(json!({ "multiplayerCores": { "markdown": true, "text": true, "any-file": true } })));
        self.docs_up();
    }

    fn alive(&mut self) -> bool {
        self.child.try_wait().expect("try_wait").is_none()
    }

    /// The docs lines of its log.
    fn docs_log(&self) -> String {
        let log = std::fs::read_to_string(&self.log).expect("the daemon's log");
        log.lines().filter(|l| (l.contains("[docs]") && l.contains("WARN")) || l.contains("panicked")).collect::<Vec<_>>().join(" | ")
    }

    fn try_http(&self, method: &str, path: &str, body: Option<&J>) -> Option<(u16, J)> {
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(60))).expect("timeout");
        let b = body.map(J::to_string).unwrap_or_default();
        let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len());
        s.write_all(head.as_bytes()).ok()?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).ok()?;
        let text = String::from_utf8_lossy(&raw);
        let status = text.split_whitespace().nth(1)?.parse().ok()?;
        let body = text.split_once("\r\n\r\n")?.1;
        Some((status, serde_json::from_str(body).unwrap_or_else(|_| J::from(body))))
    }

    fn http(&self, method: &str, path: &str, body: Option<J>) -> (u16, J) {
        let sep = if path.contains('?') { '&' } else { '?' };
        let path = format!("{path}{sep}token={}", self.owner);
        // A write too soon after the last waits as long as it is told to.
        for _ in 0..20 {
            let (s, j) = self.try_http(method, &path, body.as_ref()).unwrap_or_else(|| panic!("{method} {path}: no answer: {}", self.docs_log()));
            match j["error"]["retryAfterMs"].as_u64().filter(|_| s == 429) {
                Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
                None => return (s, j),
            }
        }
        panic!("{method} {path}: still held to the edit rate after 20 tries");
    }

    fn ok(&self, method: &str, path: &str, body: Option<J>) -> J {
        let (s, j) = self.http(method, path, body);
        assert_eq!(s, 200, "{method} {path}: {j}");
        j
    }
}

fn store_path(home: &Path) -> PathBuf {
    data_dir(home).join("docs.redb")
}

fn doc(home: &Path, name: &str) -> PathBuf {
    home.join("ws").join("papers").join(name)
}

/// The document's next content: `was` and a line more, or, for the image, a
/// valid image with another layer.
fn next(name: &str, was: &[u8], line: &str) -> Vec<u8> {
    match name {
        IMAGE => image(line),
        _ => [was, line.as_bytes()].concat(),
    }
}

fn image(layer: &str) -> Vec<u8> {
    psd::psd_file(false, &[psd::Lay::new("Logo").id(7), psd::Lay::new(layer.trim()).id(9)], &[], &[])
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// The document's content as the daemon gives it.
fn read(d: &Daemon, p: &Path) -> Vec<u8> {
    let j = d.ok("GET", &format!("/cli/docs/read?path={}", p.display()), None);
    match j["text"].as_str() {
        Some(t) => t.as_bytes().to_vec(),
        None => base64::engine::general_purpose::STANDARD.decode(j["bytesB64"].as_str().unwrap_or_else(|| panic!("text or bytes: {j}"))).expect("base64"),
    }
}

/// The whole document replaced by `to`, and on disk when this returns.
fn write(d: &Daemon, p: &Path, live: bool, to: &[u8]) {
    let body = if live {
        json!({ "path": p, "base": "live", "text": std::str::from_utf8(to).expect("text") })
    } else {
        let v = d.ok("GET", &format!("/cli/docs/status?path={}", p.display()), None)["version"].as_u64().expect("version");
        json!({ "path": p, "base": v.to_string(), "bytesB64": b64(to) })
    };
    d.ok("POST", "/cli/docs/write", Some(body));
    let f = d.ok("POST", "/cli/docs/flush", Some(json!({ "path": p })));
    assert_eq!(f["durable"], true, "{f}");
    assert_eq!(std::fs::read(p).expect("the file"), to, "{} on disk", p.display());
}

// ── The test ─────────────────────────────────────────────────────────

/// What a person reads about a damaged document, word for word.
const WORDS: &str = "This document's saved history is damaged, so it can't be opened here. Your file is safe and unchanged. \
     You can go on in a copy of it. Its history stays here until somebody has looked at it.";

/// The kit's names of the records damaged here: for the log, never in an
/// answer.
const RECORDS: &[&str] = &["doc meta", "doc key", "snapshot", "log entry", "sync state", "blob sync", "blob version", "version floor", "version record", "store record"];

/// Whether `answer` is the refusal of a damaged document, whole: the code,
/// the kit's id and the words, with no record named.
fn says_damaged(answer: &J, words: &J, id: &J) -> Result<(), String> {
    let all = answer.to_string();
    let named: Vec<&&str> = RECORDS.iter().filter(|n| all.contains(**n)).collect();
    if words == WORDS && id == "MPC-E503" && named.is_empty() {
        return Ok(());
    }
    Err(format!("{named:?} {}", all.chars().take(400).collect::<String>()))
}

/// What the Live socket tells a tab that opens `p`: its first frame.
fn first_frame(d: &Daemon, p: &Path) -> J {
    let url = format!("ws://127.0.0.1:{}/cli/docs/live?token={}&doc={}&root=source", d.port, d.owner, p.display());
    let (mut ws, _) = tungstenite::connect(&url).unwrap_or_else(|e| panic!("the Live socket opens: {e}"));
    loop {
        match ws.read().expect("a frame") {
            tungstenite::Message::Text(t) => return serde_json::from_str(&t).unwrap_or_else(|e| panic!("JSON ({e}): {t}")),
            tungstenite::Message::Close(c) => panic!("closed without a frame: {c:?}"),
            _ => {}
        }
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("mkdir");
    std::fs::set_permissions(to, std::fs::metadata(from).expect("metadata").permissions()).expect("the folder's mode");
    for e in std::fs::read_dir(from).expect("read dir") {
        let e = e.expect("entry");
        let (t, to) = (e.file_type().expect("type"), to.join(e.file_name()));
        if t.is_dir() {
            copy_dir(&e.path(), &to);
        } else if t.is_file() {
            std::fs::copy(e.path(), &to).expect("copy");
        }
    }
}

#[test]
fn one_damaged_document_never_takes_the_others_down() {
    let root = std::env::temp_dir().join(format!("k2-dmg-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&root).expect("root");
    let root = root.canonicalize().expect("canonical root");
    let home = root.join("home");
    let ws = home.join("ws").join("papers");
    std::fs::create_dir_all(&ws).expect("workspace");

    // ── People work, and the daemon is killed ──
    for (name, live) in ALL {
        let first = match *name {
            IMAGE => image("Title"),
            _ if *live => b"start\n".to_vec(),
            _ => vec![0u8, 159, 146, 150],
        };
        std::fs::write(doc(&home, name), first).expect("file");
    }
    let mut d = Daemon::start(&home, 0);
    d.set_up(&ws);
    // Over 2 MiB of changes: the kit compacts the log into a snapshot. Then
    // a few small ones on top of it, so there are updates too.
    write(&d, &doc(&home, TEXT), true, "a line of text\n".repeat(160_000).as_bytes());
    for n in 1..=3 {
        for (name, live) in ALL {
            let p = doc(&home, name);
            let was = std::fs::read(&p).expect("its file");
            write(&d, &p, *live, &next(name, &was, &format!("line {n}\n")));
        }
    }
    d.kill();
    let killed = root.join("as-killed");
    copy_dir(&home, &killed);

    // ── It starts again, undamaged, and is stopped the normal way ──
    let mut d = Daemon::start(&home, 1);
    d.docs_up();
    for (name, _) in ALL {
        let p = doc(&home, name);
        assert_eq!(read(&d, &p), std::fs::read(&p).expect("its file"), "{name} after the kill, nothing damaged");
    }
    d.stop();
    let stopped = root.join("as-stopped");
    copy_dir(&home, &stopped);

    // ── One damaged row at a time, after each ──
    let mut failed: Vec<String> = Vec::new();
    let mut n = 2;
    for (stop, as_left) in [(Stop::Killed, &killed), (Stop::Normal, &stopped)] {
        for (kind, which, then, how) in KINDS {
            std::fs::remove_dir_all(&home).expect("clear the home");
            copy_dir(as_left, &home);
            n += 1;
            match std::panic::catch_unwind(|| one_kind(&home, n, stop, which, *then, *how)) {
                Ok(()) => println!("[damaged-store] {stop:?}, {kind}: ok"),
                Err(p) => {
                    let why = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
                    failed.push(format!("{stop:?}, {kind}: {}", why.unwrap_or_else(|| "a panic without words".into())));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{} of {} cases failed:\n- {}", failed.len(), 2 * KINDS.len(), failed.join("\n- "));
    let _ = std::fs::remove_dir_all(&root);
}

fn one_kind(home: &Path, n: usize, stop: Stop, which: &str, then: Then, how: fn(&redb::WriteTransaction, u64)) {
    let damaged = doc(home, which);
    let file = std::fs::read(&damaged).expect("its file");
    damage(&store_path(home), stop, which, how);
    let mut d = Daemon::start(home, n);
    // The store opens, whatever one document's row is like.
    let running = |d: &Daemon| d.ok("GET", "/cli/docs/cores", None)["saves"]["running"] == "grouped";
    d.wait("the docs store, open or refused", |d| running(d) || d.docs_log().contains("failed to open"));
    assert!(running(&d), "one damaged row keeps the whole docs store shut: {}", d.docs_log());

    // Asked for first, so whatever it does to the daemon the others meet.
    // Each answer is the whole refusal, or the document as it was.
    let mut answers: Vec<(&str, Result<Then, String>)> = Vec::new();
    for route in ["status", "read"] {
        let (status, j) = d.http("GET", &format!("/cli/docs/{route}?path={}", damaged.display()), None);
        answers.push((route, if status == 200 { Ok(Works) } else { says_damaged(&j, &j["error"]["hint"], &j["error"]["id"]).map(|()| Refused) }));
    }
    if which == TEXT {
        let f = first_frame(&d, &damaged);
        answers.push(("a tab", if f["type"] == "welcome" { Ok(Works) } else { says_damaged(&f, &f["message"], &f["error"]["id"]).map(|()| Refused) }));
    }

    for (name, live) in ALL.iter().filter(|(name, _)| *name != which) {
        let p = doc(home, name);
        let was = std::fs::read(&p).expect("its file");
        assert_eq!(read(&d, &p), was, "{name} opens with what it held");
        let want = next(name, &was, "after the damage\n");
        write(&d, &p, *live, &want);
        assert_eq!(read(&d, &p), want, "{name} took the edit");
    }
    for name in ["notes.md", "plain.txt"] {
        assert_eq!(first_frame(&d, &doc(home, name))["type"], "welcome", "{name} opens in a tab");
    }
    assert!(d.alive(), "the daemon stays up: {}", d.docs_log());
    assert_eq!(d.try_http("GET", "/boot-status", None).expect("an answer").1["phase"], "ready");
    assert!(!d.docs_log().contains("panicked"), "no thread of it panicked: {}", d.docs_log());
    assert_eq!(std::fs::read(&damaged).expect("its file"), file, "the damaged document's file is as it was");
    // Last, so that a failure here says the others were fine.
    let told: Vec<Then> = answers.iter().filter_map(|(_, a)| a.as_ref().ok().copied()).collect();
    let whole = told.len() == answers.len() && told.iter().all(|t| *t == told[0]);
    assert!(whole && (then == Either || then == told[0]), "every other document works, but the damaged one ({then:?}) answered {answers:?}");
    if told[0] == Refused {
        assert!(d.docs_log().contains("has a damaged record in the docs store"), "the log names the document: {}", d.docs_log());
        return;
    }
    let live = ALL.iter().any(|(name, live)| *name == which && *live);
    assert_eq!(read(&d, &damaged), file, "it opens with what it held");
    let want = next(which, &file, "in the damaged one\n");
    write(&d, &damaged, live, &want);
    assert_eq!(read(&d, &damaged), want, "it took the edit");
    println!("[damaged-store] {stop:?}: the damaged document works");
}

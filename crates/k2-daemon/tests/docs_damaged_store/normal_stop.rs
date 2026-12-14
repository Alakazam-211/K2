//! A normal stop of the real daemon while people have a document open: the
//! next daemon goes on as if nothing had happened.

use tokio_tungstenite::tungstenite::Message;

use super::long_sleep::{open, Tab};
use super::*;

/// Types `w1 w2 ...` into an open document until the socket ends. What the
/// server said it had, in order.
pub(super) fn types_until_the_end(mut t: Tab) -> Vec<String> {
    let mut had = Vec::new();
    let mut text = t.text.take().expect("text");
    for op in 1.. {
        let word = format!("w{op} ");
        let edit = json!({"type":"edit","op":op,"root":"source","base":t.version,"hunks":[{"start":text.len(),"end":text.len(),"insert":word}]});
        if t.ws.send(Message::Text(edit.to_string())).is_err() {
            return had;
        }
        let answer = loop {
            match t.ws.read() {
                Ok(Message::Text(f)) => {
                    let f: J = serde_json::from_str(&f).expect("JSON");
                    if f["op"] == op {
                        break f;
                    }
                    assert_ne!(f["code"], "core_off", "a stop is no switched-off core: {f}");
                }
                Ok(Message::Close(_)) | Err(_) => return had,
                Ok(_) => {}
            }
        };
        match answer["error"]["details"]["retry_after_ms"].as_u64() {
            Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
            None => {
                assert_eq!(answer["type"], "ack", "{answer}");
                t.version = answer["version"].as_u64().expect("version");
                text.push_str(&word);
                had.push(word);
            }
        }
    }
    had
}

struct After {
    /// Whether the store was still marked as open when the daemon was gone.
    marked_open: bool,
    /// What the typing tab was told is in, and the document at the next start.
    typed: Vec<String>,
    text: String,
    file: String,
    /// The document's version then, and its next edit's.
    version: u64,
    next: u64,
}

/// Five tabs have a document open, one of them typing; the daemon is stopped
/// the normal way in the middle of it and starts again.
fn stop_under_a_typing_tab() -> After {
    let root = std::env::temp_dir().join(format!("k2-stp-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&root).expect("root");
    let root = root.canonicalize().expect("canonical root");
    let home = root.join("home");
    let ws = home.join("ws").join("papers");
    std::fs::create_dir_all(&ws).expect("workspace");
    let p = doc(&home, "open.md");
    std::fs::write(&p, "text: ").expect("file");
    let mut d = Daemon::start(&home, 0);
    d.set_up(&ws);
    let owner = d.owner.clone();
    let others: Vec<Tab> = (0..4).map(|_| open(&d, &owner, &p, "")).collect();
    let typist = open(&d, &owner, &p, "");
    let typing = std::thread::spawn(move || types_until_the_end(typist));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !String::from_utf8_lossy(&read(&d, &p)).contains("w10 ") {
        assert!(Instant::now() < deadline, "the tab never got to type ten words");
        std::thread::sleep(Duration::from_millis(50));
    }
    d.stop();
    let typed = typing.join().expect("the typing tab");
    drop(others);
    let marked_open = {
        let db = redb::Database::open(store_path(&home)).expect("the store");
        let r = db.begin_read().expect("read");
        let v = r.open_table(META).expect("meta").get("grouped_open").expect("get").map(|v| v.value());
        v == Some(1)
    };
    let mut d = Daemon::start(&home, 1);
    d.docs_up();
    let owner = d.owner.clone();
    let file = std::fs::read_to_string(&p).expect("its file");
    let mut back = open(&d, &owner, &p, "");
    let (version, text) = (back.version, back.text.clone().expect("text"));
    back.types(1, text.len(), "!");
    let next = back.version;
    d.stop();
    let _ = std::fs::remove_dir_all(&root);
    println!("[stop] marked open: {marked_open}; {} words answered, the last {:?}; version {version}, then {next}", typed.len(), typed.last());
    After { marked_open, typed, text, file, version, next }
}

#[test]
fn a_normal_stop_with_an_open_tab_skips_no_version() {
    let a = stop_under_a_typing_tab();
    assert!(!a.marked_open, "the next start takes this stop for a crash");
    assert_eq!(a.next, a.version + 1, "the next edit's version");
}

/// A guard, no proof that the store was closed cleanly: the words an answer
/// promised are safe without that too.
#[test]
fn what_was_typed_just_before_a_normal_stop_is_there_after_the_start() {
    let a = stop_under_a_typing_tab();
    let typed = format!("text: {}", a.typed.concat());
    assert!(a.typed.len() >= 10, "{} words", a.typed.len());
    assert!(a.text.starts_with(&typed), "every word the server had answered is in the document: {typed:?} in {:?}", a.text);
    assert_eq!(a.file, a.text, "and in the file, before anybody opens it");
}

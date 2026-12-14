//! A hand-off (an update without a pause) while people have a document open
//! and somebody uses an App: the old daemon lives on for the App's
//! connection, and live documents must not wait for its end.
//!
//! Five tabs have a document open and one of them types. The daemon hands
//! off while an App answers slowly through it. Whatever the tabs do with the
//! old daemon's goodbye ([`Tabs`]), the new daemon has live documents on
//! within seconds, the old one still running, with every word that was
//! answered; and a tab that asks too early is told to try again, never that
//! live documents are off.

use std::sync::mpsc;

use tokio_tungstenite::tungstenite::Message;

use super::long_sleep::{open, Tab};
use super::normal_stop::types_until_the_end;
use super::*;

/// How long the App takes to answer, and so how long the old daemon lives.
const APP_ANSWERS_IN: Duration = Duration::from_secs(25);
/// When live documents must be back. The old daemon's end is no help then.
const BACK_WITHIN: Duration = Duration::from_secs(15);
/// When this test stops asking: well after the old daemon's end.
const GIVES_UP: Duration = Duration::from_secs(50);

/// What the four tabs that don't type do.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tabs {
    /// Read, and answer the close, as the app does.
    Answer,
    /// Keep the connection and answer nothing, with room for what is sent.
    Silent,
    /// Keep the connection and read nothing (a laptop that went to sleep),
    /// with more on the way than the connection takes: the daemon's send to
    /// them doesn't end.
    Stuck,
}

/// The daemon that took over: not this test's child, so ended by its pid.
struct Successor(i32);

impl Drop for Successor {
    fn drop(&mut self) {
        // SAFETY: a signal to the pid the new daemon wrote in its own lock.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

struct AppsOf(PathBuf);

impl Drop for AppsOf {
    fn drop(&mut self) {
        app_fixture::reap_apps_under(&self.0);
    }
}

/// An App answering in [`APP_ANSWERS_IN`] through the daemon `d`.
fn a_slow_app_answer(d: &Daemon, home: &Path) -> std::thread::JoinHandle<Option<u16>> {
    app_fixture::require_python3();
    let ws = home.join("ws").join("apps");
    let folder = app_fixture::app_folder(&ws.join("slow-app"), "slow", "1.0.0", "v1");
    let j = d.ok("POST", "/cli/projects/add-without-git", Some(json!({ "path": ws, "seedWiki": false, "seedAgentsMd": false })));
    let id = j["id"].as_str().or(j["project"]["id"].as_str()).unwrap_or_else(|| panic!("a workspace: {j}")).to_string();
    d.ok("POST", "/cli/app/install", Some(json!({ "app": "slow", "workspace": id, "engine": "process" })));
    let j = d.ok("POST", "/cli/app/deploy", Some(json!({ "app": "slow", "folder": folder, "wait": 60 })));
    assert_eq!(j["deployment"]["result"], "live", "{j}");
    let port = d.ok("GET", "/cli/app/inspect?app=slow", None)["app"]["frontPort"].as_u64().expect("its port") as u16;
    let (asked, is_asked) = mpsc::channel();
    let answer = std::thread::spawn(move || {
        asked.send(()).expect("the test waits");
        app_fixture::http_get(port, &format!("/slow={}", APP_ANSWERS_IN.as_secs())).map(|(s, _)| s)
    });
    is_asked.recv().expect("asked");
    std::thread::sleep(Duration::from_millis(300));
    answer
}

/// What a tab is told that asks the daemon for the document now: `None` is
/// the document.
fn told(d: &Daemon, p: &Path) -> Option<String> {
    let url = format!("ws://127.0.0.1:{}/cli/docs/live?token={}&doc={}&root=source", d.port, d.owner, p.display());
    let mut ws = match tungstenite::connect(&url) {
        Ok((ws, _)) => ws,
        Err(e) => return Some(format!("no socket: {}", e.to_string().chars().take(60).collect::<String>())),
    };
    loop {
        match ws.read() {
            Ok(Message::Text(t)) => {
                let f: J = serde_json::from_str(&t).expect("JSON");
                return (f["type"] != "welcome").then(|| format!("{} {}", f["reason"], f["code"]));
            }
            Ok(Message::Close(c)) => return Some(format!("closed {:?}", c.map(|c| u16::from(c.code)))),
            Ok(_) => {}
            Err(e) => return Some(format!("ended: {e}")),
        }
    }
}

fn hand_off_under(tabs: Tabs) {
    let root = std::env::temp_dir().join(format!("k2-hof-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&root).expect("root");
    let root = root.canonicalize().expect("canonical root");
    let home = root.join("home");
    let ws = home.join("ws").join("papers");
    std::fs::create_dir_all(&ws).expect("workspace");
    let p = doc(&home, "open.md");
    std::fs::write(&p, "text: ").expect("file");
    let _apps = AppsOf(home.clone());
    let envs = [("K2_APPS", "1"), ("K2_APPS_PROCESS", "1"), ("K2_TUNNEL_LEASE", "off"), ("K2_CONNECT_BASE", "http://127.0.0.1:1"), ("K2_HANDOFF_DROPIN", "off")];
    let mut d = Daemon::start_with(&home, 0, &envs);
    d.set_up(&ws);
    let owner = d.owner.clone();

    let mut others: Vec<Tab> = (0..4).map(|_| open(&d, &owner, &p, "")).collect();
    let mut typist = open(&d, &owner, &p, "");
    if tabs == Tabs::Stuck {
        // More than a connection's buffers take, and gone again from the text.
        let (at, big) = (typist.text.as_ref().expect("text").len(), "x".repeat(1 << 20));
        for n in 0..12 {
            typist.settled(100 + 2 * n, at, at, &big);
            typist.settled(101 + 2 * n, at, at + big.len(), "");
        }
    }
    let reading: Vec<_> = if tabs == Tabs::Answer {
        let each = others.drain(..).map(|mut t| std::thread::spawn(move || while t.ws.read().is_ok() {}));
        each.collect()
    } else {
        Vec::new()
    };
    let app = a_slow_app_answer(&d, &home);
    let typing = std::thread::spawn(move || types_until_the_end(typist));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !String::from_utf8_lossy(&read(&d, &p)).contains("w10 ") {
        assert!(Instant::now() < deadline, "the tab never got to type ten words");
        std::thread::sleep(Duration::from_millis(50));
    }

    // ── The hand-off ─────────────────────────────────────────────────
    let old = d.child.id() as i32;
    let lock = data_dir(&home).join("daemon.lock");
    let (s, j) = d.http("POST", "/cli/daemon/handoff", Some(json!({})));
    assert_eq!(s, 202, "{j}");
    let since = Instant::now();
    let of = |f: &Path| std::fs::read_to_string(f).unwrap_or_default().trim().to_string();
    d.wait("the new daemon", |_| of(&lock).parse::<i32>().is_ok_and(|p| p != old));
    let _new = Successor(of(&lock).parse().expect("its pid"));
    d.wait("the new daemon's token", |d| of(&data_dir(&home).join("daemon.token")) != d.owner);
    d.owner = of(&data_dir(&home).join("daemon.token"));
    d.wait("the new daemon ready", |d| d.try_http("GET", &format!("/cli/daemon/handoff/status?token={}", d.owner), None).is_some_and(|(s, j)| s == 200 && j["bootedFromHandoff"] == true));
    let ready = since.elapsed();

    // ── Live documents ───────────────────────────────────────────────
    let mut answers: Vec<(String, Duration)> = Vec::new();
    let mut old_gone = None;
    let back = loop {
        if old_gone.is_none() && !d.alive() {
            old_gone = Some(since.elapsed());
        }
        match told(&d, &p) {
            None => break Some(since.elapsed()),
            Some(t) if answers.last().is_none_or(|(last, _)| *last != t) => answers.push((t, since.elapsed())),
            Some(_) => {}
        }
        if since.elapsed() > GIVES_UP {
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let old_lives = d.alive();
    let log = std::fs::read_to_string(&d.log).expect("log");
    for l in log.lines().filter(|l| l.contains("docs store")) {
        println!("[hof] {tabs:?} log: {l}");
    }
    println!("[hof] {tabs:?}: ready after {ready:.1?}; live documents back after {back:.1?}; the old daemon lives: {old_lives} (seen gone after {old_gone:.1?}); told meanwhile: {answers:.1?}");
    let typed = typing.join().expect("the typing tab");
    let back = back.unwrap_or_else(|| panic!("{tabs:?}: live documents never came back"));
    assert!(back < BACK_WITHIN && old_lives, "{tabs:?}: live documents came back after {back:.1?} (the old daemon lives: {old_lives})");
    assert!(answers.iter().all(|(t, _)| t == "closed Some(1012)"), "{tabs:?}: a tab that asks meanwhile is told to try again: {answers:?}");

    // ── And whole ────────────────────────────────────────────────────
    let typed = format!("text: {}", typed.concat());
    let mut t = open(&d, &d.owner, &p, "");
    let (version, text) = (t.version, t.text.clone().expect("text"));
    assert!(text.starts_with(&typed), "every word that was answered is in the document: {typed:?} in {text:?}");
    t.types(1, text.len(), "!");
    assert_eq!(t.version, version + 1, "no version is skipped");
    drop((others, t));
    for r in reading {
        r.join().expect("a reading tab");
    }
    assert_eq!(app.join().expect("the App's answer"), Some(200), "the App's answer came through the old daemon");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn live_documents_are_back_after_a_hand_off_with_open_tabs() {
    hand_off_under(Tabs::Answer);
}

#[test]
fn live_documents_are_back_after_a_hand_off_with_tabs_that_answer_nothing() {
    hand_off_under(Tabs::Silent);
}

#[test]
fn live_documents_are_back_after_a_hand_off_with_a_tab_the_daemon_cannot_send_to() {
    hand_off_under(Tabs::Stuck);
}

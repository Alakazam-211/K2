//! Every step's precondition and rollback, on the fake machine
//! ([`super::fake::FakeOs`]). The scene: K2 0.46.20 installed and running
//! (app, daemon, menu-bar job, CLI links), K5 in /Applications launching
//! the takeover; K5's daemon moves the home at boot (L4, 12-02 ruling).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value;

use super::fake::{FakeOs, K5Daemon, Node};
use super::hooks::{HandStep, Place};
use super::os::{Job, Kind, Os, OtherUser};
use super::plan::{CliLink, Plan};
use super::*;

const HOME: &str = "/Users/p";
const OLD: &str = "/Users/p/.k2";
const NEW: &str = "/Users/p/.k5";
const K2_APP: &str = "/Applications/K2.app";
const K5_APP: &str = "/Applications/K5.app";
const K2_CLI: &str = "/Applications/K2.app/Contents/Resources/cli/k2";
const K5_CLI: &str = "/Applications/K5.app/Contents/Resources/cli/k5";
const K5_DAEMON: &str = "/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k5-daemon";
const AGENTS: &str = "/Users/p/Library/LaunchAgents";
const JDIR: &str = "/Users/p/Library/Application Support/dev.k5.app";
const JOURNAL: &str = "/Users/p/Library/Application Support/dev.k5.app/takeover-progress.json";
const HANDOFF: &str = "/Users/p/Library/Application Support/dev.k5.app/k2-handoff.json";
const FLAG_OLD: &str = "/Users/p/.k2/takeover-pending.json";

fn job(label: &str) -> Job {
    Job { label: label.into(), file: PathBuf::from(format!("{AGENTS}/{label}.plist")) }
}

fn k5_daemon() -> K5Daemon {
    K5Daemon { old: OLD.into(), new: NEW.into(), passes_peer_check: true, commits: true, leaves_flag: false }
}

fn scene() -> FakeOs {
    let os = FakeOs::new();
    os.put(&format!("{OLD}/k2.db"), "db");
    os.put(&format!("{OLD}/daemon.port"), "38000");
    os.put(&format!("{K2_APP}/Contents/MacOS/k2"), "app");
    os.put(K2_CLI, &format!("#!/bin/bash\nK2_CLI_VERSION={}\n", crate::takeover_marker::bridge_version()));
    os.put(K5_CLI, "k5");
    os.put(K5_DAEMON, "k5d");
    os.put(&format!("{AGENTS}/dev.k2.daemon.plist"), "k2 daemon plist");
    os.put(&format!("{AGENTS}/dev.k2.menubar.plist"), "k2 menubar plist");
    os.loaded.borrow_mut().extend(["dev.k2.daemon".to_string(), "dev.k2.menubar".to_string()]);
    os.daemon_homes.borrow_mut().insert("dev.k2.daemon".into(), PathBuf::from(OLD));
    os.daemon_versions.borrow_mut().insert(PathBuf::from(OLD), crate::takeover_marker::bridge_version().into());
    os.k5_daemons.borrow_mut().insert("dev.k5.daemon".into(), k5_daemon());
    os.link(&format!("{HOME}/.local/bin/k2"), K2_CLI);
    os.link("/usr/local/bin/k2", K2_CLI);
    os.apps.borrow_mut().push((PathBuf::from(K2_APP), 100, true));
    os
}

fn plan() -> Plan {
    Plan {
        user_home: HOME.into(),
        old_home: OLD.into(),
        new_home: NEW.into(),
        old_app: Some(K2_APP.into()),
        new_app: K5_APP.into(),
        old_jobs: vec![job("dev.k2.daemon"), job("dev.k2.menubar"), job("dev.k2.heartbeat")],
        new_jobs: vec![job("dev.k5.daemon")],
        new_daemon_file: Some(b"k5 daemon plist".to_vec()),
        new_log_dir: None,
        cli_links: vec![
            CliLink { link: format!("{HOME}/.local/bin/k2").into(), target: K5_CLI.into(), create: false, shared: false },
            CliLink { link: format!("{HOME}/.local/bin/k5").into(), target: K5_CLI.into(), create: true, shared: false },
            CliLink { link: "/usr/local/bin/k2".into(), target: K5_CLI.into(), create: false, shared: true },
        ],
        journal: JOURNAL.into(),
        owner_binary: K5_DAEMON.into(),
        owner_kind: "macos-app".into(),
        owner_id: "dev.k5.app".into(),
        by_version: "0.47.0".into(),
        quit_secs: 5,
        stop_secs: 5,
        ready_secs: 5,
    }
}

/// The handoff file's state.
fn handoff_state(os: &FakeOs) -> Option<String> {
    let v: Value = serde_json::from_str(&os.text(HANDOFF)?).ok()?;
    v.get("state").and_then(Value::as_str).map(str::to_string)
}

/// What "K2 is in charge, exactly as before" means on the fake.
fn assert_k2_in_charge(os: &FakeOs) {
    assert_eq!(os.node(OLD), Some(Node::Dir), "the old home is a real folder again");
    assert_eq!(os.node(NEW), None, "no new home (never a fresh ~/.k5, D4)");
    assert_eq!(os.text(&format!("{OLD}/k2.db")).as_deref(), Some("db"));
    assert_eq!(os.node(FLAG_OLD), None, "the pending flag is gone");
    assert_eq!(os.text(&format!("{AGENTS}/dev.k2.daemon.plist")).as_deref(), Some("k2 daemon plist"));
    assert_eq!(os.text(&format!("{AGENTS}/dev.k2.menubar.plist")).as_deref(), Some("k2 menubar plist"));
    assert_eq!(os.node(&format!("{AGENTS}/dev.k5.daemon.plist")), None, "the new job's file is gone");
    assert!(os.job_loaded("dev.k2.daemon") && os.job_loaded("dev.k2.menubar"), "K2's jobs loaded");
    assert!(!os.job_loaded("dev.k5.daemon"), "the new daemon is not loaded");
    assert!(os.daemon_ready(Path::new(OLD)), "K2's daemon answers");
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K2_CLI.into())));
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k5")), None);
    assert_eq!(os.node("/usr/local/bin/k2"), Some(Node::Link(K2_CLI.into())));
    assert_eq!(os.node(JOURNAL), None, "the progress record is gone");
    assert!(os.engine_lock.borrow().is_none(), "the engine holds no lock");
    assert!(os.two_daemons.borrow().is_empty(), "two daemons at once: {:?}", os.two_daemons.borrow());
}

/// The receiver's two steps as C6 will plug them in, recording what they
/// did; the vault step's undo and after-undo log their deletes.
struct FakeReceiver {
    os: Rc<FakeOs>,
    vault_items: RefCell<bool>,
}

struct Receive<'a>(&'a FakeReceiver);
struct WriteVault<'a>(&'a FakeReceiver);

impl HandStep for Receive<'_> {
    fn id(&self) -> &'static str {
        "receive-handover"
    }
    fn place(&self) -> Place {
        Place::BeforeQuit
    }
    fn preflight(&self, _: &Plan) -> Result<(), String> {
        Ok(())
    }
    fn apply(&self, _: &Plan) -> Result<(String, Value), String> {
        // K2's daemon must still serve.
        if !self.0.os.daemon_ready(Path::new(OLD)) {
            return Err("K2's daemon isn't serving".into());
        }
        Ok(("received".into(), serde_json::json!({"sessionSha256": "c".repeat(64), "importRecord": {"v": 1, "result": "received", "hosts": 2}})))
    }
    fn undo(&self, _: &Plan, _: &Value) -> Result<(), String> {
        Ok(())
    }
}

impl HandStep for WriteVault<'_> {
    fn id(&self) -> &'static str {
        "write-vault-key"
    }
    fn place(&self) -> Place {
        Place::WhileLocked
    }
    fn preflight(&self, _: &Plan) -> Result<(), String> {
        Ok(())
    }
    fn apply(&self, _: &Plan) -> Result<(String, Value), String> {
        // Only once K2's daemon has exited (the receiver's rule).
        if self.0.os.daemon_ready(Path::new(OLD)) {
            return Err("k2-still-running".into());
        }
        *self.0.vault_items.borrow_mut() = true;
        Ok(("written".into(), Value::Null))
    }
    fn undo(&self, _: &Plan, _: &Value) -> Result<(), String> {
        Ok(())
    }
    fn after_undo(&self, _: &Plan, committed: bool) -> Result<(), String> {
        assert!(!committed, "an undo never runs after the commit");
        *self.0.vault_items.borrow_mut() = false;
        self.0.os.log.borrow_mut().push("delete-k5-vault-items".into());
        Ok(())
    }
}

fn idx(os: &FakeOs, line: &str) -> usize {
    os.logged(line).unwrap_or_else(|| panic!("{line} not in {:#?}", os.log.borrow()))
}

#[test]
fn happy_path_takes_over_in_the_v2_order() {
    let os = Rc::new(scene());
    let rx = FakeReceiver { os: os.clone(), vault_items: RefCell::new(false) };
    let (r, w) = (Receive(&rx), WriteVault(&rx));
    let t = Takeover::new(plan(), &*os, vec![&r as &dyn HandStep, &w]);
    assert_eq!(
        t.step_names(),
        vec![PENDING_FLAG, "receive-handover", QUIT_OLD_APP, STOP_OLD, RETIRE_OLD_JOBS, "write-vault-key", RELEASE_HOME, START_NEW, RELINK_CLI, AWAIT_MARKER]
    );
    let out = t.run();
    assert!(matches!(out, Outcome::Done(_)), "{out:?}");
    // The home moved (by K5's daemon), the marker is there, the flag gone.
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())));
    assert_eq!(os.text(&format!("{NEW}/k2.db")).as_deref(), Some("db"));
    assert!(marker::present(&*os, Path::new(NEW)));
    assert_eq!(os.kind(Path::new(FLAG_OLD)), Kind::Missing);
    assert_eq!(os.node(&format!("{NEW}/takeover-pending.json")), None);
    // The handoff file: committed, with the served session's digest.
    assert_eq!(handoff_state(&os).as_deref(), Some("committed"));
    assert!(os.text(HANDOFF).unwrap().contains(&"c".repeat(64)));
    // K2's jobs retired, K5's running.
    assert!(!os.job_loaded("dev.k2.daemon") && !os.job_loaded("dev.k2.menubar"));
    assert!(os.job_loaded("dev.k5.daemon"));
    assert_eq!(os.node(&format!("{AGENTS}/dev.k2.daemon.plist")), None);
    assert!(*rx.vault_items.borrow());
    // The import record the engine wrote in K2's home before the move is
    // in ~/.k5 now (never a ~/.k5 made early).
    assert!(os.text(&format!("{NEW}/app-state/k2-handover.json")).unwrap().contains("\"received\""));
    // The links (G3).
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())));
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k5")), Some(Node::Link(K5_CLI.into())));
    assert_eq!(os.node("/usr/local/bin/k2"), Some(Node::Link(K5_CLI.into())));
    // The order: the flag first, K2 stopped before the lock is taken, the
    // lock let go (D3) and the socket open before K5's daemon starts, and
    // K5's daemon told "go" before it moved.
    let flag = idx(&os, &format!("write {FLAG_OLD}"));
    let term = idx(&os, "term 100");
    let bootout = idx(&os, "bootout dev.k2.daemon");
    let take = idx(&os, &format!("lock-take {OLD}"));
    let release = idx(&os, "lock-release");
    let gate = idx(&os, "gate-open");
    let start = idx(&os, "bootstrap dev.k5.daemon");
    let go = idx(&os, "gate-go dev.k5.daemon");
    assert!(flag < term && term < bootout && bootout < take && take < release && release < gate && gate < start && start < go, "{:#?}", os.log.borrow());
    assert!(os.started_under_engine_lock.borrow().is_empty(), "K5's daemon started while the engine held a lock");
    assert!(os.engine_lock.borrow().is_none());
    assert!(os.two_daemons.borrow().is_empty());
}

/// D3's bite: an open handle under the home stops the takeover before K5's
/// daemon starts (on Windows it would stop the rename); K2 is back.
#[test]
fn d3_a_handle_left_under_the_home_stops_before_k5_starts() {
    let os = scene();
    os.leaked_handles.borrow_mut().push(PathBuf::from(format!("{OLD}/logs/app.log")));
    let out = Takeover::new(plan(), &os, vec![]).run();
    match out {
        Outcome::RolledBack { step, why } => {
            assert_eq!(step, RELEASE_HOME);
            assert!(why.contains("logs/app.log"), "{why}");
        }
        other => panic!("{other:?}"),
    }
    assert!(os.logged("bootstrap dev.k5.daemon").is_none(), "K5's daemon never started");
    assert_k2_in_charge(&os);
    assert_eq!(handoff_state(&os).as_deref(), Some("aborted"));
}

/// D3: the lock the engine took at stop-old is the one handle it must
/// close; held on, K5's daemon would find a daemon running and never move.
#[test]
fn d3_release_home_closes_the_engines_lock() {
    let os = scene();
    // While K2's daemon serves the home its lock can't be taken.
    assert!(!os.take_lock(Path::new(OLD), 1).unwrap());
    os.loaded.borrow_mut().clear();
    assert!(os.take_lock(Path::new(OLD), 1).unwrap());
    assert_eq!(os.open_handles_under(&[PathBuf::from(OLD)]).unwrap(), vec![PathBuf::from(format!("{OLD}/daemon.lock"))]);
    let t = Takeover::new(plan(), &os, vec![]);
    assert!(t.release_home().is_ok());
    assert!(os.open_handles_under(&[PathBuf::from(OLD), PathBuf::from(NEW)]).unwrap().is_empty());
}

/// T62 / MUST 2 (D5): K2's Restore ran while the engine waited for
/// daemon.lock; the engine re-reads the flag once it holds the lock and,
/// finding it gone, aborts: nothing moves, K2 runs.
#[test]
fn t62_the_engine_aborts_when_k2_restored_meanwhile() {
    let os = scene();
    *os.k2_restores_meanwhile.borrow_mut() = true;
    let out = Takeover::new(plan(), &os, vec![]).run();
    match out {
        Outcome::RolledBack { step, why } => {
            assert_eq!(step, STOP_OLD);
            assert!(why.starts_with(RESTORED_BY_K2), "{why}");
        }
        other => panic!("{other:?}"),
    }
    assert!(os.logged("bootstrap dev.k5.daemon").is_none());
    assert!(os.logged(&format!("rename {AGENTS}/dev.k2.daemon.plist -> {JOURNAL}.d/dev.k2.daemon.plist")).is_none(), "no job retired");
    assert_k2_in_charge(&os);
}

/// The bite for MUST 2: without the re-read the takeover would go on.
/// (Proved by the source: stop-old reads the flag after it holds the lock.)
#[test]
fn t62_the_reread_comes_after_the_lock() {
    let src = include_str!("mod.rs");
    let body = &src[src.find("fn stop_old(&self)").unwrap()..];
    let body = &body[..body.find("\n    fn ").unwrap()];
    let take = body.find("self.os.take_lock(").expect("the lock");
    let reread = body.find("self.os.kind(&self.plan.pending_flag()) == Kind::Missing").expect("the re-read");
    assert!(take < reread);
}

/// MUST 3 (T62): the undo deletes K5's vault items before the handoff
/// file says aborted, and while the pending flag still keeps K2 off.
#[test]
fn t62_vault_items_go_before_aborted_and_before_the_flag() {
    let os = Rc::new(scene());
    let rx = FakeReceiver { os: os.clone(), vault_items: RefCell::new(false) };
    let (r, w) = (Receive(&rx), WriteVault(&rx));
    let out = Takeover::new(plan(), &*os, vec![&r as &dyn HandStep, &w]).with_fail_after(Some("write-vault-key".into())).run();
    assert!(matches!(out, Outcome::RolledBack { .. }), "{out:?}");
    assert!(!*rx.vault_items.borrow());
    assert!(os.text(&format!("{OLD}/app-state/k2-handover.json")).unwrap().contains("\"failed\""), "the import record says failed");
    let deleted = idx(&os, "delete-k5-vault-items");
    let flag_gone = idx(&os, &format!("remove {FLAG_OLD}"));
    let aborted = os.log.borrow().iter().rposition(|l| l == &format!("write {HANDOFF}")).unwrap();
    assert!(deleted < flag_gone && flag_gone < aborted, "{:#?}", os.log.borrow());
    assert_eq!(handoff_state(&os).as_deref(), Some("aborted"));
    assert_k2_in_charge(&os);
}

/// The handoff file lives in K5's journal folder, never in ~/.k5 (v2.4).
#[test]
fn t62_the_handoff_file_is_only_in_the_journal_folder() {
    let os = scene();
    let _ = Takeover::new(plan(), &os, vec![]).with_fail_after(Some(STOP_OLD.into())).run();
    assert!(os.log.borrow().iter().filter(|l| l.contains("k2-handoff.json")).all(|l| l == &format!("write {HANDOFF}")));
    assert_eq!(os.node(&format!("{NEW}/k2-handoff.json")), None);
}

/// T45 (12-02 form): a daemon that fails the engine's peer check gets no
/// go, moves nothing, and the takeover undoes itself.
#[test]
fn t45_no_go_for_a_daemon_that_fails_the_peer_check() {
    let os = scene();
    os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().passes_peer_check = false;
    let out = Takeover::new(plan(), &os, vec![]).run();
    assert!(matches!(&out, Outcome::RolledBack { step, why } if step == START_NEW && why.starts_with("peer-check")), "{out:?}");
    assert!(os.logged("gate-close").is_some(), "the socket closes");
    assert_k2_in_charge(&os);
}

/// 11.3 (3) and D4: a K2 daemon that slips in before K5's daemon starts
/// makes K5's move refuse; K5's daemon runs on ~/.k2 as it is, makes no
/// fresh ~/.k5, and the takeover undoes itself.
#[test]
fn d4_a_k2_daemon_that_slips_in_makes_the_move_refuse() {
    struct SlipIn<'a>(&'a FakeOs);
    impl HandStep for SlipIn<'_> {
        fn id(&self) -> &'static str {
            "slip-in"
        }
        fn place(&self) -> Place {
            Place::BeforeStart
        }
        fn preflight(&self, _: &Plan) -> Result<(), String> {
            Ok(())
        }
        fn apply(&self, _: &Plan) -> Result<(String, Value), String> {
            // An older K2 daemon (or one started with the lock bypassed).
            self.0.loaded.borrow_mut().insert("dev.k2.daemon".into());
            Ok((String::new(), Value::Null))
        }
        fn undo(&self, _: &Plan, _: &Value) -> Result<(), String> {
            Ok(())
        }
    }
    let os = scene();
    let slip = SlipIn(&os);
    let out = Takeover::new(plan(), &os, vec![&slip as &dyn HandStep]).run();
    assert!(matches!(&out, Outcome::RolledBack { step, .. } if step == START_NEW), "{out:?}");
    assert_eq!(os.node(NEW), None, "no fresh ~/.k5");
    assert_eq!(os.node(OLD), Some(Node::Dir));
    assert!(!os.job_loaded("dev.k5.daemon"));
}

/// D4: the engine's undo of start-new runs the home move's undo, which
/// also retires a `planned` journal a stopped move left in ~/.k2.
#[test]
fn d4_the_undo_clears_a_planned_journal_in_the_old_home() {
    let os = scene();
    os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().passes_peer_check = false;
    os.put(&format!("{OLD}/run/k5-move/move.json"), r#"{"phase":"planned"}"#);
    let _ = Takeover::new(plan(), &os, vec![]).run();
    assert_eq!(os.node(&format!("{OLD}/run/k5-move/move.json")), None);
    assert!(os.node(&format!("{OLD}/run/k5-move/rolled-back-1.json")).is_some());
    assert!(os.logged(&format!("run {K5_DAEMON} {UNDO_HOME_ARG}")).is_some());
}

/// Undo after a failure at every step: K2 in charge, exactly as before.
#[test]
fn every_step_undoes_cleanly() {
    let names = {
        let os = scene();
        Takeover::new(plan(), &os, vec![]).step_names()
    };
    for step in names.into_iter().filter(|s| *s != AWAIT_MARKER) {
        let os = scene();
        // No commit: K5's daemon commits as it answers ready, and after the
        // commit nothing is undone (its own test below).
        os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().commits = false;
        let out = Takeover::new(plan(), &os, vec![]).with_fail_after(Some(step.into())).run();
        assert!(matches!(&out, Outcome::RolledBack { step: s, .. } if s == step), "{step}: {out:?}");
        assert_k2_in_charge(&os);
        assert_eq!(os.apps.borrow().iter().filter(|a| a.2).count(), 1, "{step}: K2.app runs again");
        assert_eq!(handoff_state(&os).as_deref(), Some("aborted"), "{step}");
    }
}

/// Kill at each step (the process dies: no undo, the journal stays; its
/// lock and socket die with it). The next launch puts K2 back first, then
/// runs again and finishes. After K5's daemon committed, the next launch
/// never undoes: it finishes.
#[test]
fn kill_at_each_step_then_the_next_launch() {
    let names = {
        let os = scene();
        Takeover::new(plan(), &os, vec![]).step_names()
    };
    for step in names {
        let os = scene();
        let out = Takeover::new(plan(), &os, vec![]).with_kill_after(Some(step.into())).run();
        assert_eq!(out, Outcome::Killed(step.into()));
        // The process died.
        os.engine_lock.borrow_mut().take();
        os.gate.borrow_mut().take();
        let committed = marker::present(&os, Path::new(NEW));
        let marker_file = format!("{NEW}/{}", marker::FILE_NAME);
        let at_kill = os.node(&marker_file);
        // The person's "give it back" before the next run: refused once
        // committed, else K2 in charge.
        let undo = Takeover::new(plan(), &os, vec![]).undo();
        if committed {
            assert!(undo.is_err(), "{step}: no undo after the commit");
        } else {
            assert!(undo.is_ok(), "{step}: {undo:?}");
            assert_k2_in_charge(&os);
        }
        let again = Takeover::new(plan(), &os, vec![]).run();
        assert!(matches!(again, Outcome::Done(_) | Outcome::AlreadyDone), "{step}: {again:?}");
        assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())), "{step}");
        assert!(marker::present(&os, Path::new(NEW)), "{step}");
        assert_eq!(os.kind(Path::new(FLAG_OLD)), Kind::Missing, "{step}");
        assert_eq!(handoff_state(&os).as_deref(), Some("committed"), "{step}");
        assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())), "{step}");
        // The commit id (the Steward): the engine never writes the marker,
        // so its bytes from the commit on stay as they are through the
        // refused undo, the resume, another run and another undo.
        let written = os.node(&marker_file);
        if committed {
            assert_eq!(written, at_kill, "{step}: the marker changed after the commit");
        }
        assert!(Takeover::new(plan(), &os, vec![]).undo().is_err(), "{step}: no undo after the commit");
        assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::AlreadyDone), "{step}");
        assert_eq!(os.node(&marker_file), written, "{step}: the marker changed on a later run or undo");
    }
}

/// A daemon that committed but left the pending flag (a crash between the
/// two): the engine removes it; the takeover is done.
#[test]
fn a_flag_left_after_the_commit_is_removed() {
    let os = scene();
    os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().leaves_flag = true;
    let out = Takeover::new(plan(), &os, vec![]).run();
    match out {
        Outcome::Done(notes) => assert!(notes.iter().any(|n| n.contains("removed")), "{notes:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(os.kind(Path::new(FLAG_OLD)), Kind::Missing);
}

/// No marker from K5's daemon: no commit; everything is undone.
#[test]
fn no_commit_is_undone() {
    let os = scene();
    os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().commits = false;
    let out = Takeover::new(plan(), &os, vec![]).run();
    assert!(matches!(&out, Outcome::RolledBack { step, .. } if step == AWAIT_MARKER), "{out:?}");
    assert_k2_in_charge(&os);
}

#[test]
fn preconditions_refuse_with_nothing_changed() {
    let check = |setup: &dyn Fn(&FakeOs), want: &str| {
        let os = scene();
        setup(&os);
        let before = os.tree.borrow().clone();
        let out = Takeover::new(plan(), &os, vec![]).run();
        match &out {
            Outcome::Refused(why) => assert!(why.contains(want), "{want}: {why}"),
            Outcome::NothingToTakeOver(why) => assert!(why.contains(want), "{want}: {why}"),
            other => panic!("{want}: {other:?}"),
        }
        assert_eq!(*os.tree.borrow(), before, "{want}: nothing changed");
    };
    check(&|os| os.tree.borrow_mut().retain(|k, _| !k.starts_with(OLD)), "is not there");
    check(
        &|os| {
            os.tree.borrow_mut().retain(|k, _| !k.starts_with(OLD));
            os.mkdir(NEW);
            os.put(&format!("{NEW}/k2.db"), "db");
            os.link(OLD, NEW);
        },
        "not a real folder",
    );
    check(&|os| os.put(&format!("{NEW}/k2.db"), "x"), "both homes");
    check(&|os| os.put(FLAG_OLD, "{}"), "pending flag");
    check(
        &|os| {
            os.daemon_versions.borrow_mut().insert(PathBuf::from(OLD), "0.46.19".into());
        },
        "k2-too-old",
    );
    check(
        &|os| {
            os.daemon_versions.borrow_mut().clear();
        },
        "k2-too-old",
    );
    check(&|os| os.put(&format!("{OLD}/app-state/k2-handover.json"), r#"{"v":1,"result":"stored"}"#), "stored here already");
    check(&|os| os.put(&format!("{OLD}/run/stop-intent.json"), &format!(r#"{{"at":{}}}"#, os.now_secs() - 10)), "asked for");
    check(&|os| os.link(JDIR, "/tmp/elsewhere"), "journal folder");
    let mut p = plan();
    p.new_app = "/private/var/folders/x/AppTranslocation/y/d/K5.app".into();
    let os = scene();
    assert!(matches!(Takeover::new(p, &os, vec![]).run(), Outcome::Refused(w) if w.contains("translocated")));
}

/// K2's version from the app when its daemon doesn't answer.
#[test]
fn k2s_version_from_the_app_when_the_daemon_is_down() {
    let os = scene();
    os.daemon_versions.borrow_mut().clear();
    os.app_versions.borrow_mut().insert(PathBuf::from(K2_APP), crate::takeover_marker::bridge_version().into());
    assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::Done(_)));
}

/// An earlier, empty `~/.k5` (D4: a start that made one) doesn't block the
/// takeover: K5's move sets it aside. (The fake models the preflight.)
#[test]
fn an_empty_leftover_new_home_is_not_both_real_in_preflight() {
    let os = scene();
    os.mkdir(NEW);
    let out = Takeover::new(plan(), &os, vec![]).run();
    assert!(matches!(out, Outcome::Done(_)), "{out:?}");
    assert_eq!(os.node(&format!("{NEW}.unused-1")), Some(Node::Dir), "set aside, never deleted");
    // One with content stays a refusal.
    let os = scene();
    os.put(&format!("{NEW}/vault/vault.db"), "x");
    assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::Refused(_)));
}

/// PRD 14 (T20b): another account that uses K2 (or can't be read) keeps
/// /usr/local/bin's link and K2.app.
#[test]
fn t20b_the_multi_user_guard_keeps_shared_things() {
    for why in ["has-k2", "unreadable"] {
        let os = scene();
        *os.others.borrow_mut() = Some(Ok(vec![OtherUser { name: "b".into(), why: why.into() }]));
        let t = Takeover::new(plan(), &os, vec![]);
        assert!(matches!(t.run(), Outcome::Done(_)));
        assert_eq!(os.node("/usr/local/bin/k2"), Some(Node::Link(K2_CLI.into())), "{why}");
        assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())));
        os.put(&format!("{NEW}/app-state/k2-handover.json"), r#"{"v":1,"result":"stored","rekey":"done","k2Copies":"removed"}"#);
        os.apps.borrow_mut().clear();
        let trash = t.trash_old().unwrap();
        assert!(trash.contains("stays"), "{trash}");
        assert!(os.node(K2_APP).is_some());
    }
    // Listing the accounts fails: fail closed.
    let os = scene();
    *os.others.borrow_mut() = Some(Err("dscl failed".into()));
    assert!(matches!(Takeover::new(plan(), &os, vec![]).run(), Outcome::Done(_)));
    assert_eq!(os.node("/usr/local/bin/k2"), Some(Node::Link(K2_CLI.into())));
}

/// The Trash waits for a finished takeover and both retire results.
#[test]
fn the_trash_waits_for_both_retire_modes() {
    let os = scene();
    let t = Takeover::new(plan(), &os, vec![]);
    assert!(t.trash_old().is_err(), "no takeover yet");
    assert!(matches!(t.run(), Outcome::Done(_)));
    os.apps.borrow_mut().clear();
    assert!(t.trash_old().unwrap_err().contains("import record"));
    // The receiver lane's record: `k2Copies` pending until the re-key and
    // both retire modes ran; `left` is retried while K2.app is there.
    for copies in ["pending", "left", "kept"] {
        os.put(&format!("{NEW}/app-state/k2-handover.json"), &format!(r#"{{"v":1,"result":"stored","rekey":"done","k2Copies":"{copies}"}}"#));
        assert!(t.trash_old().unwrap_err().contains(copies), "{copies}: K2.app stays");
        assert!(os.node(K2_APP).is_some());
    }
    os.put(&format!("{NEW}/app-state/k2-handover.json"), r#"{"v":1,"result":"stored","rekey":"done","k2Copies":"removed"}"#);
    assert!(t.trash_old().unwrap().contains("Trash"));
    assert_eq!(os.node(K2_APP), None);
    assert!(os.node("/Trash/K2.app").is_some());
}

/// An undo that fails keeps the journal (and the flag, so no K2 starts on a
/// half-undone switch), and says so; the next launch finishes it.
#[test]
fn an_undo_that_fails_keeps_the_journal_and_the_flag() {
    let os = scene();
    os.k5_daemons.borrow_mut().get_mut("dev.k5.daemon").unwrap().commits = false;
    os.fail("run", "k5-daemon");
    let out = Takeover::new(plan(), &os, vec![]).with_fail_after(Some(START_NEW.into())).run();
    assert!(matches!(&out, Outcome::RollbackIncomplete { .. }), "{out:?}");
    assert!(os.node(JOURNAL).is_some());
    assert!(os.kind(Path::new(FLAG_OLD)) != Kind::Missing, "the flag keeps K2 off");
    os.clear_fails();
    assert!(Takeover::new(plan(), &os, vec![]).undo().is_ok());
    assert_k2_in_charge(&os);
}

#[test]
fn the_mac_plan_finds_everything_from_the_user_home() {
    let own = super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5", "k2"], version: "0.47.0" };
    let p = Plan::for_this_mac(Path::new("/Users/p"), Path::new(K5_APP), Path::new(K5_DAEMON), Path::new(K5_CLI), &own).unwrap();
    assert_eq!(p.old_home, PathBuf::from("/Users/p/.k2"));
    assert_eq!(p.new_home, PathBuf::from("/Users/p/.k5"), "always ~/.k5, whatever machine.home says");
    // MUST 4: the journal folder K2 reads the handoff file from.
    assert_eq!(p.journal_dir(), crate::k5_bridge::handoff::journal_dir(Path::new("/Users/p")).unwrap());
    assert!(!p.journal.starts_with(&p.old_home) && !p.journal.starts_with(&p.new_home));
    assert_eq!(p.pending_flag(), PathBuf::from("/Users/p/.k2/takeover-pending.json"));
    assert!(p.cli_links.iter().any(|l| l.shared && l.link.starts_with("/usr/local/bin")));
    assert!(p.cli_links.iter().filter(|l| !l.shared).all(|l| l.link.starts_with("/Users/p/.local/bin")));
}

#[test]
fn the_linux_plan_uses_the_user_units_and_no_shared_links() {
    let own = super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &[], cli_names: &["k5"], version: "0.47.0" };
    let unit = super::plan::linux_unit("K5 daemon", Path::new("/home/p/.local/lib/k5/k2-daemon"));
    assert!(unit.contains("RestartPreventExitStatus=77"));
    let p = Plan::for_this_linux(Path::new("/home/p"), Path::new("/home/p/Applications/K5.AppImage"), Path::new("/home/p/.local/lib/k5/k2-daemon"), Path::new("/home/p/.local/lib/k5/k5"), "k2-daemon.service", unit.into_bytes(), &own).unwrap();
    assert_eq!(p.old_jobs[0].label, "k2-daemon.service");
    assert_eq!(p.new_jobs[0].file, PathBuf::from("/home/p/.config/systemd/user/k2-daemon.service"));
    assert!(p.old_app.is_none());
    assert!(p.cli_links.iter().all(|l| !l.shared));
    assert_eq!(p.owner_kind, "systemd-user");
}

/// The guard's rule over the directory service's homes (S4).
#[test]
fn the_guard_reads_homes_and_fails_closed() {
    use super::os::{guard_from_homes, parse_dscl_homes, parse_passwd_homes};
    let base = std::env::temp_dir().join(format!("k5-guard-{}", uuid::Uuid::new_v4()));
    for u in ["me", "b", "c", "d", "e", "ext"] {
        std::fs::create_dir_all(base.join(u)).unwrap();
    }
    std::fs::create_dir_all(base.join("b/.k2")).unwrap();
    std::fs::create_dir_all(base.join("c/.k5")).unwrap();
    std::os::unix::fs::symlink(base.join("c/.k5"), base.join("c/.k2")).unwrap();
    // The Steward's SHOULD: K2's home on another disk (a link that isn't
    // to the account's own ~/.k5) is K2 in use.
    std::os::unix::fs::symlink(base.join("ext"), base.join("e/.k2")).unwrap();
    let text = format!(
        "_spotlight /var/empty\nme {}\nb {}\nc {}\nd {}\ne {}\nnobody /var/empty\ngone {}\n",
        base.join("me").display(),
        base.join("b").display(),
        base.join("c").display(),
        base.join("d").display(),
        base.join("e").display(),
        base.join("gone").display()
    );
    let homes = parse_dscl_homes(&text);
    let uses = |h: &Path| -> Result<bool, String> {
        if h.ends_with("d") {
            Err("EACCES".into())
        } else {
            super::os::home_uses_k2(h)
        }
    };
    let got = guard_from_homes(&base.join("me"), &homes, &uses);
    assert_eq!(
        got,
        vec![
            OtherUser { name: "b".into(), why: "has-k2".into() },
            OtherUser { name: "d".into(), why: "unreadable".into() },
            OtherUser { name: "e".into(), why: "has-k2".into() },
        ],
        "c was taken over (a link to its own ~/.k5); e's K2 home is on another disk; me is this account; system and missing homes don't count"
    );
    let pw = parse_passwd_homes("root:x:0:0::/root:/bin/sh\nb:x:1000:1000::/home/b:/bin/bash\nnobody:x:65534:65534::/nonexistent:/usr/sbin/nologin\n");
    assert_eq!(pw, vec![("b".to_string(), PathBuf::from("/home/b"))]);
    std::fs::remove_dir_all(&base).unwrap();
}

/// The rehearsal's dry run: the plan and the steps, nothing written (not
/// even K5's journal folder); a refusal is the one a real run would give.
#[test]
fn the_dry_run_changes_nothing() {
    let os = scene();
    let before = os.tree.borrow().clone();
    let lines = Takeover::new(plan(), &os, vec![]).dry_run().unwrap();
    assert!(lines.iter().any(|l| l.starts_with("steps: pending-flag")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("/usr/local/bin/k2")));
    assert_eq!(*os.tree.borrow(), before, "nothing written");
    assert!(os.log.borrow().is_empty(), "{:?}", os.log.borrow());
    os.daemon_versions.borrow_mut().insert(PathBuf::from(OLD), "0.46.19".into());
    assert!(matches!(Takeover::new(plan(), &os, vec![]).dry_run(), Err(Outcome::Refused(w)) if w.contains("k2-too-old")));
}

/// A step after the commit that fails undoes nothing (K5 owns the home).
#[test]
fn a_failure_after_the_commit_undoes_nothing() {
    let os = scene();
    let out = Takeover::new(plan(), &os, vec![]).with_fail_after(Some(RELINK_CLI.into())).run();
    match out {
        Outcome::Done(notes) => assert!(notes.iter().any(|n| n.contains("after the commit")), "{notes:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(os.node(OLD), Some(Node::Link(NEW.into())));
    assert!(marker::present(&os, Path::new(NEW)));
    assert_eq!(handoff_state(&os).as_deref(), Some("committed"));
}

/// The engine names no lock fd anywhere: K5's daemon takes daemon.lock
/// itself (11.3 as ruled 12-02).
#[test]
fn the_engine_passes_no_lock() {
    let src = include_str!("mod.rs");
    for word in ["send_lock", "SCM_RIGHTS", "K2_HANDOFF_FD", "recv_fd"] {
        assert!(!src.contains(word), "{word} in the engine");
    }
}

#[path = "review_tests.rs"]
mod review;

#[path = "review2_tests.rs"]
mod review2;

#[path = "switch_0473_tests.rs"]
mod switch_0473;

#[path = "switch_0475_tests.rs"]
mod switch_0475;

//! The owner's notice and the status answers while Threads refuse calls.

use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Board {
    open: RefCell<Vec<(String, String)>>,
    bodies: RefCell<Vec<String>>,
    closed: RefCell<Vec<String>>,
    /// Nothing can be filed (the database is on the full disk too).
    full: std::cell::Cell<bool>,
}

impl Tickets for Board {
    fn file(&self, title: &str, body: &str) -> Result<(), String> {
        if self.full.get() {
            return Err("database or disk is full".into());
        }
        let id = format!("t{}", self.bodies.borrow().len());
        self.open.borrow_mut().push((title.into(), id));
        self.bodies.borrow_mut().push(body.into());
        Ok(())
    }
    fn open(&self) -> Result<Vec<(String, String)>, String> {
        Ok(self.open.borrow().clone())
    }
    fn close(&self, id: &str, _note: &str) -> Result<(), String> {
        self.open.borrow_mut().retain(|(_, i)| i != id);
        self.closed.borrow_mut().push(id.into());
        Ok(())
    }
}

impl Board {
    fn titles(&self) -> Vec<String> {
        self.open.borrow().iter().map(|(t, _)| t.clone()).collect()
    }
}

fn fault(phase: Phase, secs_ago: i64) -> Option<Fault> {
    Some(Fault {
        phase,
        since_ms: chrono::Utc::now().timestamp_millis() - secs_ago * 1000,
        cause: "No space left on device (os error 28)".into(),
        disk_full: true,
    })
}

const FULL: &str = "Threads can't be saved on box: the disk is full";

fn look(w: &mut Watch, b: &Board, f: Option<Fault>, at: u64) {
    w.tick(f, Duration::from_secs(at), "box", b, &|| true);
}

#[test]
fn one_ticket_per_trouble_and_it_closes_by_itself() {
    let (b, mut w) = (Board::default(), Watch::default());
    look(&mut w, &b, None, 0);
    look(&mut w, &b, fault(Phase::Closed, 3), 10);
    assert!(b.titles().is_empty(), "a blip is not a ticket");
    look(&mut w, &b, fault(Phase::Closed, 13), 20);
    look(&mut w, &b, fault(Phase::Unproven, 23), 30);
    look(&mut w, &b, fault(Phase::Closed, 33), 40);
    assert_eq!(b.titles(), [FULL]);
    let body = b.bodies.borrow()[0].clone();
    assert!(body.contains("No space left on device"), "{body}");
    assert!(body.contains("without a restart"), "{body}");
    look(&mut w, &b, None, 50);
    look(&mut w, &b, None, 60);
    assert_eq!(*b.closed.borrow(), ["t0"]);
    // The next trouble is a new ticket.
    look(&mut w, &b, fault(Phase::Closed, 15), 70);
    assert_eq!(b.titles(), [FULL]);
    assert_eq!(b.bodies.borrow().len(), 2);
}

#[test]
fn a_damaged_file_is_told_at_once_and_on_its_own_ticket() {
    let (b, mut w) = (Board::default(), Watch::default());
    look(&mut w, &b, fault(Phase::Closed, 20), 0);
    look(&mut w, &b, fault(Phase::Damaged("the file is empty".into()), 0), 10);
    look(&mut w, &b, fault(Phase::Damaged("the file is empty".into()), 10), 20);
    assert_eq!(b.titles(), [FULL, "Threads are off on box: the Thread store is damaged"]);
    let body = b.bodies.borrow()[1].clone();
    assert!(body.contains("the file is empty"), "{body}");
    assert!(body.contains("kept as it is and no new one was made"), "{body}");
}

#[test]
fn a_ticket_the_full_disk_refused_is_tried_again_and_filed_afterwards() {
    let (b, mut w) = (Board::default(), Watch::default());
    b.full.set(true);
    look(&mut w, &b, fault(Phase::Closed, 60), 0);
    b.full.set(false);
    look(&mut w, &b, fault(Phase::Closed, 70), 10);
    assert!(b.titles().is_empty(), "not before a minute");
    look(&mut w, &b, fault(Phase::Closed, 120), 60);
    assert_eq!(b.titles(), [FULL]);

    // The trouble ended before a ticket could be filed: told afterwards,
    // and that ticket is the owner's to close.
    let (b, mut w) = (Board::default(), Watch::default());
    b.full.set(true);
    look(&mut w, &b, fault(Phase::Closed, 170), 0);
    b.full.set(false);
    look(&mut w, &b, None, 60);
    look(&mut w, &b, None, 70);
    assert_eq!(b.titles(), ["Threads were paused for about 3 min on box: the disk was full"]);
    assert!(b.closed.borrow().is_empty());
}

#[test]
fn a_ticket_from_an_earlier_run_is_not_filed_twice_and_closes_only_when_threads_work() {
    let b = Board::default();
    b.open.borrow_mut().push((FULL.into(), "old".into()));
    let mut w = Watch::default();
    look(&mut w, &b, fault(Phase::Closed, 60), 0);
    assert_eq!(b.titles(), [FULL]);

    let mut w = Watch::default();
    w.tick(None, Duration::from_secs(0), "box", &b, &|| false);
    assert_eq!(b.titles(), [FULL], "the store doesn't answer: the ticket stays");
    w.tick(None, Duration::from_secs(10), "box", &b, &|| true);
    assert_eq!(*b.closed.borrow(), ["old"]);
}

/// A daemon that handed its store off has no trouble any more, and no
/// store either: it says nothing about Threads working again.
#[test]
fn nothing_is_called_over_before_threads_work() {
    let (b, mut w) = (Board::default(), Watch::default());
    b.full.set(true);
    look(&mut w, &b, fault(Phase::Closed, 60), 0);
    b.full.set(false);
    w.tick(None, Duration::from_secs(60), "box", &b, &|| false);
    assert!(b.titles().is_empty(), "{:?}", b.titles());
    look(&mut w, &b, None, 70);
    assert_eq!(b.titles(), ["Threads were paused for about 1 min on box: the disk was full"]);
}

/// Telling afterwards still closes what an earlier run left open.
#[test]
fn a_ticket_filed_afterwards_closes_an_earlier_runs() {
    let (b, mut w) = (Board::default(), Watch::default());
    b.open.borrow_mut().push(("Threads are off on box: the Thread store is damaged".into(), "old".into()));
    b.full.set(true);
    look(&mut w, &b, fault(Phase::Closed, 60), 0);
    b.full.set(false);
    look(&mut w, &b, None, 60);
    look(&mut w, &b, None, 70);
    assert_eq!(*b.closed.borrow(), ["old"]);
    assert_eq!(b.titles(), ["Threads were paused for about 1 min on box: the disk was full"]);
}

/// The live rails: the ticket is priority 1, for the Owner and Admins.
#[test]
fn the_live_ticket_is_filed_found_and_closed() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    Live.file(FULL, "body").expect("filed");
    let open = Live.open().expect("open");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].0, FULL);
    let item = k2_core::feedback::get_item(&open[0].1).expect("item");
    assert_eq!((item.priority, item.agent_name.as_str()), (1, "Threads"));
    Live.close(&open[0].1, "over").expect("closed");
    assert!(Live.open().expect("open").is_empty());
}

#[test]
fn status_answers_say_it_only_while_it_lasts() {
    let store = k2_core::overlay::store::scoped_for_test();
    let settings = k2_core::app_settings::AppSettings::default();
    let boot = || crate::boot_status::full_view_value(&settings);
    assert_eq!(health_body(), r#"{"status":"ok"}"#);
    assert_eq!(status_member(), "");
    assert!(boot().get("threadStore").is_none());

    store.disk(store::DiskMode::Dead);
    store::sweep_client_ids(0).expect_err("the disk is gone");
    assert_eq!(health_body(), r#"{"status":"degraded"}"#);
    let body = boot();
    assert_eq!(body["phase"], crate::boot_status::phase_str(), "the phase is the daemon's, not the store's");
    let t = &body["threadStore"];
    assert_eq!(t["state"], "closed", "{t}");
    assert_eq!(t["diskFull"], false, "{t}");
    assert!(t["detail"].as_str().is_some_and(|d| d.starts_with("Threads are paused after a disk error")), "{t}");
    let status: serde_json::Value = serde_json::from_str(&format!(r#"{{"pid":1{}}}"#, status_member())).expect("json");
    assert_eq!(status["threadStore"]["state"], "closed");

    store.disk(store::DiskMode::Works);
    let at = std::time::Instant::now();
    while store::trouble().is_some() {
        assert!(at.elapsed() < Duration::from_secs(20), "never healed");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(health_body(), r#"{"status":"ok"}"#);
    assert!(boot().get("threadStore").is_none());
}

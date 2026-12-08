//! 0.47.1 walls, record mode: the boot decision, the record layout check,
//! the one gate every wall goes through, and that every passport wall in
//! `agent_isolation.rs` goes through it. Stubs only: no root call, this
//! box's placement and mode are never touched.

use std::cell::RefCell;

use serde_json::{json, Value};

use super::*;
use k2_core::agent_walls::Mode;

fn status(available: bool, record_off: Option<bool>) -> Value {
    let mut v = json!({ "available": available, "on": false, "ownerOff": false });
    if let Some(off) = record_off {
        v["ownerRecordOff"] = json!(off);
    }
    v
}

fn facts() -> Facts {
    Facts { linux: true, switch: true, owner: OwnerChoice::NotSet, helper: Ok(()), badge_status: Ok(status(true, Some(false))) }
}

#[test]
fn record_mode_by_default_only_with_the_marker_and_nothing_else_deciding() {
    assert_eq!(default_verdict(&facts()), Ok(()));

    let cases: Vec<(&str, Facts, &str)> = vec![
        ("macOS", Facts { linux: false, ..facts() }, "Linux only"),
        ("held back in this release", Facts { switch: false, ..facts() }, "not in this release"),
        ("the owner's on", Facts { owner: OwnerChoice::On, ..facts() }, "turned agent scopes on"),
        ("the owner's off", Facts { owner: OwnerChoice::Off, ..facts() }, "turned agent scopes off"),
        ("old helper", Facts { helper: helper_why(true, None), ..facts() }, "below protocol 27"),
        ("no status", Facts { badge_status: Err("timeout".into()), ..facts() }, "couldn't be read"),
        ("no marker (self-hosted)", Facts { badge_status: Ok(status(false, Some(false))), ..facts() }, "marker"),
        ("root's off", Facts { badge_status: Ok(status(true, Some(true))), ..facts() }, "root shell"),
        ("the helper doesn't say", Facts { badge_status: Ok(status(true, None)), ..facts() }, "root shell"),
    ];
    for (name, f, words) in cases {
        let e = default_verdict(&f).expect_err(name);
        assert!(e.contains(words), "{name}: {e}");
    }
}

/// Record mode is held back: only the daemon's switch turns it on, and
/// with it off nothing is asked of root.
#[test]
fn record_mode_waits_for_the_switch_and_asks_root_nothing_without_it() {
    assert!(!record_switch_on(None));
    for off in ["", "0", "off", "no", "false", "maybe"] {
        assert!(!record_switch_on(Some(off)), "{off}");
    }
    for on in ["1", "on", "TRUE", " yes "] {
        assert!(record_switch_on(Some(on)), "{on}");
    }
    let s = stub(Facts { switch: false, ..facts() }, json!({ "recordReady": true }));
    let e = start_with(&s).expect_err("held back");
    assert!(e.contains(ENV_RECORD), "{e}");
    assert!(s.calls.borrow().is_empty(), "no root call: {:?}", s.calls.borrow());
}

#[test]
fn the_helper_needs_the_protocol_and_its_flag() {
    assert_eq!(helper_why(true, Some(true)), Ok(()));
    for (p, f) in [(false, Some(true)), (true, Some(false)), (true, None), (false, None)] {
        let e = helper_why(p, f).expect_err("not served");
        assert!(e.contains("protocol 27") && e.contains(NAMESPACE), "{e}");
    }
}

#[test]
fn record_ready_reads_only_record_ready() {
    assert_eq!(record_ready(&json!({ "recordReady": true, "ready": false, "busPolicy": "missing", "delegation": "on" })), Ok(()));
    for v in [json!({ "ready": true }), json!({ "recordReady": false }), json!({ "recordReady": "true" })] {
        assert!(record_ready(&v).is_err(), "{v}");
    }
}

struct Stub {
    facts: Facts,
    answers: Vec<(&'static str, Result<Value, String>)>,
    calls: RefCell<Vec<String>>,
}

impl Host for Stub {
    fn facts(&self) -> Facts {
        self.facts.clone()
    }
    fn agents(&self, argv: &[&str]) -> Result<Value, String> {
        let key = argv.join(" ");
        self.calls.borrow_mut().push(key.clone());
        self.answers.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_else(|| panic!("no answer for agents {key}"))
    }
}

fn stub(facts: Facts, layout: Value) -> Stub {
    Stub { facts, answers: vec![("setup record", Ok(json!({ "ok": true }))), ("layout", Ok(layout))], calls: RefCell::new(Vec::new()) }
}

#[test]
fn start_sets_up_the_record_slices_then_reads_the_layout() {
    let s = stub(facts(), json!({ "recordReady": true, "scopes": [] }));
    let v = start_with(&s).expect("record mode");
    assert_eq!(v["recordReady"], json!(true));
    assert_eq!(*s.calls.borrow(), vec!["setup record".to_string(), "layout".to_string()], "never the full setup (bus policy, drop-in)");
}

#[test]
fn start_asks_root_for_nothing_when_record_mode_doesnt_apply() {
    let s = stub(Facts { badge_status: Ok(status(false, Some(false))), ..facts() }, json!({ "recordReady": true }));
    assert!(start_with(&s).is_err());
    assert!(s.calls.borrow().is_empty(), "no root call without the marker: {:?}", s.calls.borrow());
}

#[test]
fn start_is_off_when_the_slices_arent_ready_or_setup_fails() {
    let s = stub(facts(), json!({ "recordReady": false, "slices": {}, "anchors": {} }));
    let e = start_with(&s).expect_err("not ready");
    assert!(e.contains("aren't ready"), "{e}");
    let mut s = stub(facts(), json!({ "recordReady": true }));
    s.answers[0].1 = Err("no sleep program".into());
    let e = start_with(&s).expect_err("setup failed");
    assert!(e.contains("agents setup record: no sleep program"), "{e}");
    assert_eq!(*s.calls.borrow(), vec!["setup record".to_string()]);
}

/// The never-refuse rows: in record mode the gate records and refuses
/// nothing, whatever the refusal; off and enforce keep the refusal as it
/// was and record nothing. (Bite: make the record arm return
/// `Some(refusal)` and this goes red.)
#[test]
fn record_mode_refuses_nothing_and_records_each() {
    for kind in Kind::ALL {
        let mut recorded = 0;
        let out = gate(Mode::Record, format!("403 {}", kind.as_str()), || recorded += 1);
        assert_eq!(out, None, "record mode refused {kind:?}");
        assert_eq!(recorded, 1, "record mode didn't record {kind:?}");
    }
    for mode in [Mode::Off, Mode::Enforce] {
        let mut recorded = 0;
        let out = gate(mode, "403 body", || recorded += 1);
        assert_eq!(out.as_deref(), Some("403 body"), "{mode:?} keeps the refusal");
        assert_eq!(recorded, 0, "{mode:?} records nothing");
    }
}

/// Every passport wall in `agent_isolation.rs` (the audit of a
/// `passport_wrong_cgroup` or `passport_needs_socket` refusal) goes through
/// [`would_refuse`] first, in the same function. A new wall that skips it
/// would refuse in record mode: this goes red.
#[test]
fn every_passport_wall_goes_through_the_gate() {
    let src = include_str!("agent_isolation.rs");
    let body = &src[..src.find("#[cfg(test)]").unwrap_or(src.len())];
    let mut walls = 0;
    for marker in ["audit_refusal(\"agent.passport_wrong_cgroup\"", "audit_refusal(\"agent.passport_needs_socket\""] {
        for (at, _) in body.match_indices(marker) {
            walls += 1;
            let fn_start = body[..at].rfind("\nfn ").into_iter().chain(body[..at].rfind("\npub fn ")).max().expect("inside a function");
            assert!(body[fn_start..at].contains("would_refuse("), "the wall at byte {at} ({marker}) doesn't go through would_refuse");
        }
    }
    assert_eq!(walls, 3, "the passport walls counted (socket peer, TCP, a TCP body): update this test with a new wall");
}

/// The owner notice goes where the owner looks: Kessel's workspace, else
/// the oldest workspace, never a sentinel project.
#[test]
fn the_notice_goes_to_kessel_or_the_oldest_workspace_never_a_sentinel() {
    assert_eq!(notice_target(Some("kessel-ws".into()), Some("old-ws".into())).as_deref(), Some("kessel-ws"));
    assert_eq!(notice_target(None, Some("old-ws".into())).as_deref(), Some("old-ws"));
    assert_eq!(notice_target(Some("_orphan".into()), Some("old-ws".into())).as_deref(), Some("old-ws"));
    assert_eq!(notice_target(Some(" ".into()), Some("_broadcast".into())), None);
    assert_eq!(notice_target(None, None), None);
    let t = notice_text();
    assert!(t.contains("without blocking anything") && t.contains("agent isolation layout status"), "{t}");
}

#[test]
fn the_status_names_every_kind_and_what_the_mode_means() {
    let v = status_json();
    for k in Kind::ALL {
        assert_eq!(v["kinds"][k.as_str()], json!(k.words()));
    }
    assert!(v["means"].as_str().is_some_and(|m| !m.is_empty()));
    assert!(v["wouldRefuse"]["total"].is_u64());
}

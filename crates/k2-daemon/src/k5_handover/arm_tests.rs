//! T32: arm with the owner token and no person's answer serves nothing; a
//! cancel serves nothing; nothing is read before the person confirms.

use std::cell::{Cell, RefCell};

use super::*;

/// Arming is one at a time for the whole daemon; these tests take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

struct Answers(Person, Cell<u32>);
impl PersonCheck for Answers {
    fn ask(&self, reason: &str) -> Person {
        assert_eq!(reason, ARM_REASON);
        self.1.set(self.1.get() + 1);
        self.0.clone()
    }
}

fn home() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-arm-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(d.join(".k2")).unwrap();
    std::fs::create_dir_all(d.join("K5.app")).unwrap();
    d
}

fn body(h: &Path) -> Vec<u8> {
    serde_json::to_vec(&json!({"k5App": h.join("K5.app")})).unwrap()
}

fn run(person: &Answers, h: &Path, serves: bool, started: &Cell<u32>, audits: &RefCell<Vec<String>>) -> CliResponse {
    let start = |_: &Path| {
        started.set(started.get() + 1);
        Ok(4_000_000_000u64)
    };
    let audit = |c: &str, _d: &str| audits.borrow_mut().push(c.to_string());
    let env = Env { person, k2_home: h.join(".k2"), real_k2_home: Some(h.join(".k2")), serves, start: &start, audit: &audit, now: 1_000 };
    arm(&env, &body(h))
}

#[test]
fn t32_a_cancel_or_no_answer_serves_nothing() {
    let _turn = serial();
    for (answer, code) in [
        (Person::Declined("not approved".into()), "local-auth-cancelled"),
        (Person::Unavailable("no one at its screen".into()), "local-auth-unavailable"),
    ] {
        let h = home();
        let person = Answers(answer, Cell::new(0));
        let (started, audits) = (Cell::new(0), RefCell::new(vec![]));
        let r = run(&person, &h, true, &started, &audits);
        assert_eq!(r.status, "403 Forbidden");
        assert!(r.body.contains(code), "{}", r.body);
        assert!(r.body.contains("Not confirmed, so nothing was handed over."));
        assert_eq!(person.1.get(), 1, "the person was asked");
        assert_eq!(started.get(), 0, "no socket, nothing read");
        assert_eq!(audits.borrow().as_slice(), [code.to_string()], "audited");
        let rec = read_serve_record(&h.join(".k2")).unwrap().unwrap();
        assert!(rec.armed_at.is_none());
        assert!(rec.local_auth.unwrap().starts_with("not confirmed"));
    }
}

#[test]
fn t32_a_confirm_arms() {
    let _turn = serial();
    let h = home();
    let person = Answers(Person::Confirmed, Cell::new(0));
    let (started, audits) = (Cell::new(0), RefCell::new(vec![]));
    let r = run(&person, &h, true, &started, &audits);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(r.body.contains("\"armed\":true"));
    assert_eq!(started.get(), 1);
    let rec = read_serve_record(&h.join(".k2")).unwrap().unwrap();
    assert_eq!(rec.armed_at, Some(1_000));
    assert_eq!(rec.local_auth.as_deref(), Some("approved"));
}

/// Windows: the person confirms, and nothing is served.
#[test]
fn a_confirm_on_a_system_that_doesnt_serve_arms_nothing() {
    let _turn = serial();
    let h = home();
    let person = Answers(Person::Confirmed, Cell::new(0));
    let (started, audits) = (Cell::new(0), RefCell::new(vec![]));
    let r = run(&person, &h, false, &started, &audits);
    assert_eq!(r.status, "200 OK");
    assert!(r.body.contains("\"armed\":false") && r.body.contains("\"confirmed\":true"));
    assert_eq!(started.get(), 0);
}

/// One time: after a stored ack no new arm, and the person isn't even asked.
#[test]
fn a_stored_handover_refuses_a_new_arm() {
    let _turn = serial();
    let h = home();
    write_serve_record(&h.join(".k2"), &ServeRecord { v: 1, ack: Some("stored".into()), ..Default::default() }).unwrap();
    let person = Answers(Person::Confirmed, Cell::new(0));
    let (started, audits) = (Cell::new(0), RefCell::new(vec![]));
    let r = run(&person, &h, true, &started, &audits);
    assert!(r.body.contains("already-handed-over"));
    assert_eq!(person.1.get(), 0);
    assert_eq!(started.get(), 0);
}

#[test]
fn a_bad_body_or_another_home_is_refused_before_the_person_is_asked() {
    let _turn = serial();
    let h = home();
    let person = Answers(Person::Confirmed, Cell::new(0));
    let started = Cell::new(0);
    let start = |_: &Path| {
        started.set(started.get() + 1);
        Ok(1u64)
    };
    let audit = |_: &str, _: &str| {};
    for (b, real) in [
        (b"not json".to_vec(), Some(h.join(".k2"))),
        (serde_json::to_vec(&json!({"k5App": "relative/K5.app"})).unwrap(), Some(h.join(".k2"))),
        (serde_json::to_vec(&json!({"k5App": h.join("missing.app")})).unwrap(), Some(h.join(".k2"))),
        (body(&h), Some(home().join(".k2"))),
        (body(&h), None),
    ] {
        let env = Env { person: &person, k2_home: h.join(".k2"), real_k2_home: real, serves: true, start: &start, audit: &audit, now: 1 };
        let r = arm(&env, &b);
        assert_ne!(r.status, "200 OK", "{}", r.body);
    }
    assert_eq!(person.1.get(), 0);
    assert_eq!(started.get(), 0);
}

/// One arm at a time: while one request holds the person's step, another
/// is refused before the person is asked again.
#[test]
fn a_second_arm_while_one_runs_is_refused() {
    let _turn = serial();
    let h = home();
    let held = OneArm::take().expect("free");
    let person = Answers(Person::Confirmed, Cell::new(0));
    let (started, audits) = (Cell::new(0), RefCell::new(vec![]));
    let r = run(&person, &h, true, &started, &audits);
    assert!(r.body.contains("already-armed"), "{}", r.body);
    assert_eq!(person.1.get(), 0);
    drop(held);
    assert!(OneArm::take().is_some(), "released");
}

#[test]
fn the_routes_are_post_only_for_arm_and_get_only_for_status() {
    assert_eq!(route(ARM_ROUTE, false, b"").status, CliResponse::method_not_allowed().status);
    assert_eq!(route(STATUS_ROUTE, true, b"").status, CliResponse::method_not_allowed().status);
    assert!(is_route(ARM_ROUTE) && is_route(STATUS_ROUTE) && !is_route("/cli/k5-handover"));
}

#[test]
fn the_reason_starts_with_a_verb_and_names_what_moves() {
    assert!(ARM_REASON.starts_with("hand "));
    for w in ["server list", "sign-ins", "K2 Connect sign-in", "vault key", "K5", "new key"] {
        assert!(ARM_REASON.contains(w), "{w}");
    }
}

/// Rosson 12-05: "Confirm the switch" is the ONE prompt in a normal
/// switch. An arm the person approves asked exactly once (whether this
/// system serves or not). The real check offers a password on every
/// system: macOS's sheet is `deviceOwnerAuthentication` (Touch ID or the
/// login password, never biometrics only), and Windows goes to its
/// password prompt when Hello isn't set up or its prompt is closed. Never
/// the vault password.
#[test]
fn rosson_1205_confirm_the_switch_is_the_one_prompt() {
    let _turn = serial();
    for serves in [true, false] {
        let h = home();
        let person = Answers(Person::Confirmed, Cell::new(0));
        let (started, audits) = (Cell::new(0), RefCell::new(vec![]));
        let r = run(&person, &h, serves, &started, &audits);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(person.1.get(), 1, "one prompt (serves: {serves})");
        std::fs::remove_dir_all(&h).unwrap();
    }
    let la = include_str!("../vault/local_auth.rs");
    assert!(la.contains("LAPolicy::DeviceOwnerAuthentication,") && !la.contains("DeviceOwnerAuthenticationWithBiometrics"), "macOS offers the password");
    let win = include_str!("../vault/windows_presence.rs");
    assert!(win.contains("WindowsStep::AskPassword => credentials(reason)"), "Windows offers its password");
    let arm_src = include_str!("arm.rs");
    let real = &arm_src[arm_src.find("impl PersonCheck for RealPerson").expect("the real check")..];
    assert!(real.contains("local_auth::ask(") && real.contains("windows_presence::confirm("));
    assert!(!ARM_REASON.to_lowercase().contains("password"), "the words never ask for the vault password");
}

//! The agents table's daemon half (stage 1, log-only), on stubs: never a
//! root call, never this box's placement or `/boot-status` state.

use std::cell::RefCell;

use serde_json::{json, Value};

use super::*;
use crate::root_helper::{Kind, RootHelperState};

/// The helper and the placement, recorded.
struct Stub {
    placing: bool,
    helper: Result<(), String>,
    ports: Vec<u16>,
    answer: Result<Value, String>,
    asked: RefCell<Vec<String>>,
}

impl Stub {
    fn new(placing: bool) -> Self {
        Stub {
            placing,
            helper: Ok(()),
            ports: vec![41234, 41234],
            answer: Ok(json!({ "ok": true, "state": "logging", "mode": "log", "why": [], "table": true, "ports": [41234], "applied": true, "settled": true, "tries": 1 })),
            asked: RefCell::new(Vec::new()),
        }
    }
}

impl NftHost for Stub {
    fn placing(&self) -> bool {
        self.asked.borrow_mut().push("placing".into());
        self.placing
    }
    fn helper(&self) -> Result<(), String> {
        self.asked.borrow_mut().push("helper".into());
        self.helper.clone()
    }
    fn daemon_ports(&self) -> Vec<u16> {
        self.asked.borrow_mut().push("ports".into());
        self.ports.clone()
    }
    fn agents_nft(&self, tail: &[String]) -> Result<Value, String> {
        self.asked.borrow_mut().push(format!("agents nft {}", tail.join(" ")));
        self.answer.clone()
    }
}

fn why0(v: &Value) -> String {
    v["why"][0].as_str().unwrap_or_else(|| panic!("no why: {v}")).to_string()
}

/// The hook's order: scopes placed first (the layout check passed), then
/// the helper's protocol and namespace, then the daemon's port, then one
/// `agents nft apply`. Each step short of the next answers `off` with its
/// reason and calls nothing after it.
#[test]
fn apply_asks_placement_then_the_helper_then_the_port_then_applies_once() {
    let s = Stub::new(true);
    let v = apply_with(&s);
    assert_eq!(*s.asked.borrow(), ["placing", "helper", "ports", "agents nft apply 41234"], "the heartbeat port repeats the daemon's: sent once");
    assert_eq!((v["state"].as_str(), v["applied"].as_bool(), v["dropsNothing"].as_bool()), (Some("logging"), Some(true), Some(true)), "{v}");

    let s = Stub::new(false);
    let v = apply_with(&s);
    assert_eq!(*s.asked.borrow(), ["placing"], "scopes off: the helper isn't asked");
    assert_eq!(v["state"], "off");
    assert!(why0(&v).contains("only while agent scopes are placed"), "{v}");

    let mut s = Stub::new(true);
    s.helper = Err("the root helper here (protocol 20) doesn't serve the agents table (namespaces.agentnft is off)".into());
    let v = apply_with(&s);
    assert_eq!(*s.asked.borrow(), ["placing", "helper"]);
    assert_eq!(v["state"], "off");
    assert!(why0(&v).contains("namespaces.agentnft is off"), "{v}");

    let mut s = Stub::new(true);
    s.ports = vec![0, 80];
    let v = apply_with(&s);
    assert_eq!(*s.asked.borrow(), ["placing", "helper", "ports"], "no port to name: nothing sent");
    assert!(why0(&v).contains("port isn't known"), "{v}");
}

/// nft missing on the box (the helper refuses `apply` with the reason):
/// `off`, the reason as the helper said it, and nothing else fails.
#[test]
fn nft_missing_is_off_with_the_helpers_reason() {
    let mut s = Stub::new(true);
    s.answer = Err("root helper exit 4: agents nft apply refused: nft is not installed on this box (/usr/sbin/nft): the agents table is off, nothing else changes".into());
    let v = apply_with(&s);
    assert_eq!(v["state"], "off", "{v}");
    assert!(why0(&v).starts_with("agents nft apply: ") && why0(&v).contains("nft is not installed"), "{v}");
}

#[test]
fn status_reads_the_helpers_state_and_never_applies() {
    let mut s = Stub::new(true);
    s.answer = Ok(json!({ "state": "stale", "why": ["k2agents.slice/k2agents-open.slice was re-made since the table loaded (inode 7 then, 9 now)"], "table": true, "ports": [41234] }));
    let v = status_with(&s);
    assert!(s.asked.borrow().iter().all(|a| !a.contains("apply")), "{:?}", s.asked.borrow());
    assert!(s.asked.borrow().contains(&"agents nft status".to_string()));
    assert_eq!(v["state"], "stale", "{v}");
    assert!(why0(&v).contains("re-made"), "{v}");
    assert!(v.get("applied").is_none());
    // A table left loaded while scopes are off still shows, with the note.
    let s = Stub::new(false);
    let v = status_with(&s);
    assert_eq!((v["state"].as_str(), v["placing"].as_bool()), (Some("logging"), Some(false)), "{v}");
    let mut s = Stub::new(true);
    s.helper = Err("helper_needed: …".into());
    assert_eq!(status_with(&s)["state"], "off");
}

fn helper_at(protocol: u32, agentnft: Option<bool>) -> RootHelperState {
    let mut st = RootHelperState::missing();
    st.kind = Kind::Root;
    st.protocol = protocol;
    st.version_json = Some(match agentnft {
        Some(b) => json!({ "protocol": protocol, "namespaces": { "agentscope": true, "agentnft": b } }),
        None => json!({ "protocol": protocol, "namespaces": { "agentscope": true } }),
    });
    st
}

/// The gate: protocol 20 AND `namespaces.agentnft`, never the number alone.
#[test]
fn the_table_needs_protocol_20_and_its_namespace_flag() {
    assert_eq!(agentnft_why(&helper_at(20, Some(true))), None);
    assert_eq!(agentnft_why(&helper_at(21, Some(true))), None, "additive");
    let w = agentnft_why(&helper_at(19, Some(true))).expect("19 refused");
    assert!(w.starts_with("helper_needed: ") && w.contains("protocol 20") && w.contains("protocol 19"), "{w}");
    for ns in [None, Some(false)] {
        let w = agentnft_why(&helper_at(20, ns)).expect("no flag refused");
        assert!(w.contains("namespaces.agentnft is off"), "{w}");
    }
    assert!(agentnft_why(&RootHelperState::missing()).is_some());
}

#[test]
fn ports_for_apply_are_distinct_unprivileged_and_at_most_two() {
    assert_eq!(ports_for_apply(&[41234, 41234]), ["41234"]);
    assert_eq!(ports_for_apply(&[41234, 41235, 41236]), ["41234", "41235"]);
    assert_eq!(ports_for_apply(&[0, 80, 1023]), Vec::<String>::new());
    let tail: Vec<String> = std::iter::once("apply".to_string()).chain(ports_for_apply(&[41234, 41300])).collect();
    let refs: Vec<&str> = tail.iter().map(String::as_str).collect();
    assert!(k2_root_proto::agent_nft::NftVerb::parse(&refs).is_some(), "the helper parses what the daemon sends: {tail:?}");
}

/// The boot hook runs after the scope layout check and after the daemon's
/// port is set (the table names it), in the daemon's start.
#[test]
fn the_boot_hook_comes_after_the_layout_check_and_the_port() {
    let src = include_str!("daemon_main.rs");
    let at = |needle: &str| src.find(needle).unwrap_or_else(|| panic!("daemon_main.rs has no {needle}"));
    let layout = at("crate::agent_isolation::register_root_placement();");
    let port = at("k2_core::hook_config::set_port(port);");
    let hook = at("crate::agent_isolation_nft::spawn_at_boot();");
    assert!(layout < port && port < hook, "register_root_placement {layout} < set_port {port} < the agents table {hook}");
    assert_eq!(src.matches("agent_isolation_nft::").count(), 1, "applied once per start");
    // `applying` until the thread answers: never `off` read as this start's.
    assert_eq!(applying()["state"], "applying");
}

/// `/boot-status` `agentIsolation.nft`: before any apply, `off` with why;
/// after one, what it answered.
#[test]
fn boot_status_carries_the_tables_state_or_why_not() {
    let none = k2_core::agent_scope::nft_status_json(None);
    assert_eq!(none["state"], "off");
    assert!(why0(&none).contains("only while agent scopes are placed"), "{none}");
    let off = apply_with(&Stub::new(false));
    assert_eq!(k2_core::agent_scope::nft_status_json(Some(off.clone())), off);
    let v = k2_core::agent_cgroup::status_json();
    assert!(v["nft"]["state"].is_string(), "agentIsolation.nft in /boot-status: {v}");
}

/// Boot with scopes off: a table an earlier start loaded is removed (it
/// names that start's cgroups); none loaded, nothing removed. With scopes
/// on, boot is apply.
#[test]
fn boot_removes_a_left_table_while_scopes_are_off() {
    let mut s = Stub::new(false);
    s.answer = Ok(json!({ "state": "logging", "table": true, "removedTable": true }));
    let v = boot_with(&s);
    assert!(s.asked.borrow().contains(&"agents nft status".to_string()) && s.asked.borrow().contains(&"agents nft remove".to_string()), "{:?}", s.asked.borrow());
    assert_eq!((v["state"].as_str(), v["removed"].as_bool()), (Some("off"), Some(true)), "{v}");

    let mut s = Stub::new(false);
    s.answer = Ok(json!({ "state": "missing", "table": false }));
    let v = boot_with(&s);
    assert!(!s.asked.borrow().contains(&"agents nft remove".to_string()), "{:?}", s.asked.borrow());
    assert!(v.get("removed").is_none());

    let s = Stub::new(true);
    let v = boot_with(&s);
    assert!(s.asked.borrow().contains(&"agents nft apply 41234".to_string()));
    assert!(!s.asked.borrow().iter().any(|a| a.ends_with("remove")));
    assert_eq!(v["applied"], true);
}

#[test]
fn remove_says_why_and_what_went() {
    let mut s = Stub::new(true);
    s.answer = Ok(json!({ "ok": true, "removedTable": true, "removedRecord": true }));
    let v = remove_with(&s, "the owner turned scopes off");
    assert_eq!((v["state"].as_str(), v["removed"].as_bool()), (Some("off"), Some(true)), "{v}");
    assert!(why0(&v).starts_with("the owner turned scopes off: the agents table was removed"), "{v}");
    let mut s = Stub::new(true);
    s.helper = Err("helper_needed: x".into());
    assert_eq!(remove_with(&s, "x")["why"][0], "helper_needed: x");
    assert!(!s.asked.borrow().iter().any(|a| a.starts_with("agents nft")));
}

/// Review F1: a table that isn't current is applied again; a current one,
/// scopes off or no helper, nothing beyond the status call (or not even it).
#[test]
fn refresh_applies_again_only_when_the_table_is_not_current() {
    for (state, applies) in [("logging", false), ("stale", true), ("missing", true)] {
        let mut s = Stub::new(true);
        s.answer = Ok(json!({ "state": state, "table": true, "applied": true, "settled": true }));
        let v = refresh_with(&s);
        let asked = s.asked.borrow().clone();
        assert!(asked.contains(&"agents nft status".to_string()), "{state}: {asked:?}");
        assert_eq!(asked.iter().any(|a| a.starts_with("agents nft apply")), applies, "{state}: {asked:?}");
        assert_eq!(v.is_some(), applies, "{state}");
    }
    let s = Stub::new(false);
    assert!(refresh_with(&s).is_none());
    assert_eq!(*s.asked.borrow(), ["placing"], "scopes off: the helper isn't asked");
    let mut s = Stub::new(true);
    s.helper = Err("helper_needed: x".into());
    assert!(refresh_with(&s).is_none());
    assert!(!s.asked.borrow().iter().any(|a| a.starts_with("agents nft")));
}

/// The session-start trigger runs at most once a minute.
#[test]
fn the_session_check_is_limited_to_once_a_minute() {
    let t0 = std::time::Instant::now();
    assert!(due(None, t0, SESSION_CHECK_GAP));
    assert!(!due(Some(t0), t0 + std::time::Duration::from_secs(59), SESSION_CHECK_GAP));
    assert!(due(Some(t0), t0 + std::time::Duration::from_secs(60), SESSION_CHECK_GAP));
    assert_eq!((SESSION_CHECK_GAP.as_secs(), WATCH_PERIOD.as_secs()), (60, 60));
}

/// The triggers are wired: the boot thread's minute watch, an App's start
/// and stop, and a session's start.
#[test]
fn the_refresh_triggers_are_wired() {
    let me = include_str!("agent_isolation_nft.rs");
    assert!(me.contains("refresh_now(\"the minute check\")"));
    let guarded = include_str!("apps/guarded.rs");
    assert_eq!(guarded.matches("agent_isolation_nft::poke(").count(), 2, "App start and stop");
    let iso = include_str!("agent_isolation.rs");
    assert!(iso.contains("agent_isolation_nft::poke_limited("), "a session start");
}

/// Protocol 20 carries two features, each behind its own flag: a helper at
/// 20 missing one makes the daemon fall back for that feature only, in
/// both directions (the agents table off with its reason; the claim
/// marker's removal not asked).
#[test]
fn protocol_20_gates_each_feature_on_its_own_flag() {
    let at20 = |hostedclaim: bool, agentnft: bool| {
        let mut st = RootHelperState::missing();
        st.kind = Kind::Root;
        st.protocol = 20;
        st.version_json = Some(json!({ "protocol": 20, "namespaces": { "agentscope": true, "hostedclaim": hostedclaim, "agentnft": agentnft } }));
        st
    };
    for (claim, nft) in [(true, true), (true, false), (false, true), (false, false)] {
        let st = at20(claim, nft);
        assert_eq!(crate::first_owner_claim::helper_removes_marker(&st), claim, "hostedclaim={claim} agentnft={nft}");
        assert_eq!(agentnft_why(&st).is_none(), nft, "hostedclaim={claim} agentnft={nft}");
        if !nft {
            assert!(agentnft_why(&st).expect("why").contains("namespaces.agentnft is off"));
        }
    }
}

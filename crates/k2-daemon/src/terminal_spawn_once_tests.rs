use super::*;

#[test]
fn only_terminal_keys_are_spawn_keys() {
    assert!(is_spawn_key("terminal-k2-0123abcd"));
    assert!(is_spawn_key("terminal-0123abcd"));
    assert!(!is_spawn_key("terminal-"));
    assert!(!is_spawn_key("tab-0b7c"));
    assert!(!is_spawn_key("api-host-1"));
    assert!(!is_spawn_key("7f3e9c1a-proj"));
    assert!(!is_spawn_key("7f3e9c1a:hb:triage"));
}

#[test]
fn a_finished_spawn_key_refuses_and_only_the_first_run_spawns() {
    let key = "terminal-k2-deadbeef";
    // The spawn route's own run: nothing live, permit there.
    assert_eq!(decide(key, None, true), Gate::FirstRun);
    // A restored / reopened tab, a second window, a reconnect: nothing
    // live and no permit -> it already ran.
    assert_eq!(decide(key, None, false), Gate::AlreadyRan);
    // While it runs, every client attaches, as the live program.
    assert_eq!(decide(key, Some(Some("/bin/zsh".into())), false), Gate::AttachLive(Some("/bin/zsh".into())));
    assert_eq!(decide(key, Some(None), false), Gate::AttachLive(None));
    // Other keys keep their own rules.
    assert_eq!(decide("tab-abc", None, false), Gate::NotSpawnKey);
}

#[test]
fn the_permit_is_spent_once_and_withdrawn_on_drop() {
    let key = "terminal-permit-test-0a1b2c3d";
    {
        let _p = FirstRunPermit::grant(key);
        assert!(take_first_run(key), "the spawn route's permit is there");
        assert!(!take_first_run(key), "a permit is spent once");
    }
    {
        let _p = FirstRunPermit::grant(key);
    }
    assert!(!take_first_run(key), "an unspent permit is withdrawn when the route returns");
}

#[test]
fn the_gate_refuses_a_spawn_key_nothing_live_holds() {
    let key = "terminal-gate-test-1a2b3c4d";
    assert_eq!(gate(key), Gate::AlreadyRan);
    let _p = FirstRunPermit::grant(key);
    assert_eq!(gate(key), Gate::FirstRun);
    assert_eq!(gate(key), Gate::AlreadyRan, "the first run spends the permit");
}

#[test]
fn already_ran_is_a_409_with_a_sentence() {
    let r = already_ran("terminal-k2-deadbeef");
    assert_eq!(r.status, "409 Conflict");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json body");
    assert_eq!(v["error"], ALREADY_RAN);
    assert_eq!(v["agent_name"], "terminal-k2-deadbeef");
    assert!(v["message"].as_str().expect("message").contains("won't run again"));
}

#[test]
fn the_layout_tab_attaches_by_key_and_never_carries_the_command() {
    let tab = layout_tab("sid-1", "terminal-k2-deadbeef", "Release 0.47.1", true, Some("/bin/zsh"));
    assert_eq!(tab["id"], "adopted-sid-1");
    assert_eq!(tab["title"], "Release 0.47.1");
    assert_eq!(tab["locked"], true);
    assert_eq!(tab["mosaicTree"], "sid-1");
    let item = &tab["paneGroups"]["sid-1"]["items"][0];
    assert_eq!(item["type"], "terminal");
    assert_eq!(item["paneGroupId"], "sid-1");
    assert_eq!(item["attachAgentName"], "terminal-k2-deadbeef");
    assert_eq!(item["commandHint"], "zsh");
    let raw = tab.to_string();
    assert!(!raw.contains("\"command\""), "no command in the saved tab: {raw}");
    assert!(!raw.contains("\"args\""), "no args in the saved tab: {raw}");
}

#[test]
fn the_tab_title_is_the_callers_title_else_the_command() {
    assert_eq!(tab_title(Some(" Release "), Some("x")), ("Release".to_string(), true));
    assert_eq!(tab_title(None, Some("bash scripts/release.sh 0.47.1")), ("bash scripts/release.sh 0.47.1".to_string(), false));
    let long = "x".repeat(80);
    let (t, locked) = tab_title(None, Some(&long));
    assert!(!locked);
    assert_eq!(t.chars().count(), 61);
    assert!(t.ends_with('…'));
    assert_eq!(tab_title(None, None), ("Terminal".to_string(), false));
}

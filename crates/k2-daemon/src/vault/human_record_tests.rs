//! 0.47.1 walls, record mode, at the vault socket: a peer refused only for
//! its agent scope is recorded and taken as before record mode placed it in
//! a scope; every other reason still refuses; enforce and off as before.

use super::tests::{daemon_judge, person_facts};
use super::*;

const SCOPE: &str = "/k2agents.slice/k2agents-open.slice/k2-agent-ws7:0123456789abcdef.scope";

fn in_scope() -> PeerFacts {
    PeerFacts { cgroup: Some(SCOPE.into()), ..person_facts() }
}

#[test]
fn record_mode_records_the_scope_only_case_and_takes_it() {
    assert_eq!(judge_peer_in(&in_scope(), &daemon_judge(), true), Judged::Recorded { ws: "ws7".into() });
}

#[test]
fn record_mode_still_refuses_what_it_refused_before_the_scopes() {
    let j = daemon_judge();
    let env = PeerFacts { env: vec!["K2_HOOK_SOCK=/x".into()], ..in_scope() };
    assert_eq!(judge_peer_in(&env, &j, true), Judged::Refused(Refusal::SessionEnv));
    let below = PeerFacts { ancestry: vec![500, 100, 1], ..in_scope() };
    assert_eq!(judge_peer_in(&below, &j, true), Judged::Refused(Refusal::InsideK2));
    let other = PeerFacts { same_user: false, ..in_scope() };
    assert_eq!(judge_peer_in(&other, &j, true), Judged::Refused(Refusal::OtherUser));
    // An older layout's agents' leaf was refused before record mode too.
    let leaf = PeerFacts { cgroup: Some("/system.slice/k2-daemon.service/agents/a-ws2".into()), ..person_facts() };
    assert_eq!(judge_peer_in(&leaf, &j, true), Judged::Refused(Refusal::AgentCgroup));
}

#[test]
fn off_and_enforce_refuse_the_scope_as_before() {
    assert_eq!(judge_peer_in(&in_scope(), &daemon_judge(), false), Judged::Refused(Refusal::AgentCgroup));
    assert_eq!(judge_peer_in(&person_facts(), &daemon_judge(), false), Judged::Person);
    assert_eq!(judge_peer_in(&person_facts(), &daemon_judge(), true), Judged::Person);
}

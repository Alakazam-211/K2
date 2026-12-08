//! Record mode (protocol 26) on the interpreter: a record scope is never
//! refused, each would-refuse is counted by reason, and an enforcing scope
//! answers exactly as before. The bites patch the record split so a record
//! scope takes the enforcing path, and the never-refuse rows go red.

use super::super::progs::{COUNT_REC_DEV, COUNT_REC_PTY_OPEN, COUNT_REC_UNIX_CONN, COUNT_REC_UNIX_SEND, FLAG_RECORD, RECORD_SPLIT_COMMENT};
use super::*;

/// Record scopes of a third agent.
const SCOPE_R: u64 = 0xc1;
const SCOPE_R2: u64 = 0xc2;
const AGENT_C: u32 = 18;

fn rworld(n_tags: usize) -> World {
    let mut w = world(n_tags);
    w.enrol_record(SCOPE_R, AGENT_C);
    w.enrol_record(SCOPE_R2, AGENT_C);
    w
}

fn rec_counter(hook: UnixHook) -> i16 {
    match hook {
        UnixHook::StreamConnect => COUNT_REC_UNIX_CONN,
        UnixHook::MaySend => COUNT_REC_UNIX_SEND,
    }
}

fn all_record_counters(w: &World) -> [u64; 4] {
    [w.counter(COUNT_REC_UNIX_CONN), w.counter(COUNT_REC_UNIX_SEND), w.counter(COUNT_REC_PTY_OPEN), w.counter(COUNT_REC_DEV)]
}

#[test]
fn scope_values_are_agent_then_flags_8_bytes() {
    assert_eq!(scope_value(0x0102_0304, 1), [4, 3, 2, 1, 1, 0, 0, 0]);
    assert_eq!(scope_value(16, 0), [16, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(progs::SCOPE_AGENT_VALUE_SIZE, 8);
    assert_eq!(FLAG_RECORD, 1);
    // The record counters sit after the three health counters, inside the value.
    let offs = [COUNT_PAST_END, COUNT_DISAGREE, COUNT_INBOUND, COUNT_REC_UNIX_CONN, COUNT_REC_UNIX_SEND, COUNT_REC_PTY_OPEN, COUNT_REC_DEV];
    for (n, o) in offs.iter().enumerate() {
        assert_eq!(*o as usize, n * 8);
    }
    assert_eq!(progs::HEALTH_VALUE_SIZE as usize, offs.len() * 8);
}

/// The static half of the never-refuse proof: from each record split, every
/// exit reachable (following r0 through every path) allows.
#[test]
fn every_record_path_allows_on_every_exit() {
    let dev = progs::dev();
    let entries = progs::record_entries(&dev);
    assert_eq!(entries.len(), 2, "k2b_dev: one split for the pty refusals, one for the device refusals");
    for e in entries {
        assert_eq!(verify::exit_values(&dev.insns, e).unwrap(), [1].into(), "k2b_dev from {e}");
    }
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = progs::unix(hook);
        let entries = progs::record_entries(&p);
        assert_eq!(entries.len(), 1, "{}", p.name);
        assert_eq!(verify::exit_values(&p.insns, entries[0]).unwrap(), [0].into(), "{}", p.name);
    }
    // The taggers have no record path (they never refuse at all).
    assert!(progs::record_entries(&progs::pty_new()).is_empty() && progs::record_entries(&progs::pty_kill()).is_empty());
}

/// Every target an enforcing caller is refused, a record caller reaches,
/// each counted once under the hook's own counter; the disagreement
/// counter never moves for it.
#[test]
fn a_record_scope_is_never_refused_and_each_would_refuse_is_counted() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = patched(&progs::unix(hook));
        let mut w = rworld(4);
        w.allow_sock(AGENT_C, HOOK_DEV, 777);
        let own_scope = peer(&mut w, 0, &[1, SLICE1, SLICE2, SCOPE_R], None);
        let own_agent = peer(&mut w, 1, &[1, SLICE1, SLICE2, SCOPE_R2, 0xc9], None);
        let listed = peer(&mut w, 2, &[1, 0x77], Some((HOOK_DEV, 777)));
        let enforcing_agent = peer(&mut w, 3, &[1, SLICE1, SLICE2, SCOPE_B], Some((HOOK_DEV, 888)));
        let outside = peer(&mut w, 4, &[1, 0x77], Some((HOOK_DEV, 999)));
        let abstract_out = peer(&mut w, 5, &[1, 0x77], None);
        let ghost = Peer { sk: 0xdead_0000 };
        let null = Peer { sk: 0 };
        caller(&mut w, SCOPE_R, &[]);
        for (what, pe) in [("own scope", &own_scope), ("own agent", &own_agent), ("listed", &listed)] {
            assert_eq!(connect(&p, hook, &mut w, pe), 0, "{hook:?}: {what}");
        }
        assert_eq!(all_record_counters(&w), [0; 4], "{hook:?}: an allowed call is no would-refuse");
        let would = [("an enforcing agent's socket", &enforcing_agent), ("outside", &outside), ("abstract", &abstract_out), ("unreadable", &ghost), ("null", &null)];
        for (what, pe) in would {
            assert_eq!(connect(&p, hook, &mut w, pe), 0, "{hook:?}: record mode never refuses ({what})");
        }
        assert_eq!(w.counter(rec_counter(hook)), would.len() as u64, "{hook:?}: each would-refuse counted");
        let other = if hook == UnixHook::StreamConnect { COUNT_REC_UNIX_SEND } else { COUNT_REC_UNIX_CONN };
        assert_eq!(w.counter(other), 0, "{hook:?}: only its own hook's counter");
        assert_eq!((w.counter(COUNT_DISAGREE), w.counter(COUNT_INBOUND)), (0, 0), "{hook:?}: no disagreement, no inbound");
        // From a child cgroup of the record scope: the same.
        caller(&mut w, SCOPE_R, &[0xd1]);
        assert_eq!(connect(&p, hook, &mut w, &outside), 0);
        assert_eq!(w.counter(rec_counter(hook)), would.len() as u64 + 1);
    }
}

/// The fenced path is unchanged: an enforcing caller next to record scopes
/// is refused where it was, counted as a disagreement, never as a record.
#[test]
fn an_enforcing_scope_still_refuses_beside_record_scopes() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = patched(&progs::unix(hook));
        let mut w = rworld(4);
        let outside = peer(&mut w, 0, &[1, 0x77], Some((HOOK_DEV, 999)));
        let record_peer = peer(&mut w, 1, &[1, SLICE1, SLICE2, SCOPE_R], None);
        caller(&mut w, SCOPE_A1, &[]);
        assert_eq!(connect(&p, hook, &mut w, &outside), ECONNREFUSED_NEG as i64, "{hook:?}");
        assert_eq!(connect(&p, hook, &mut w, &record_peer), ECONNREFUSED_NEG as i64, "{hook:?}: another agent's record scope");
        assert_eq!(w.counter(COUNT_DISAGREE), 2);
        assert_eq!(all_record_counters(&w), [0; 4], "{hook:?}");
    }
}

#[test]
fn record_scopes_of_load_time_test_agents_allow_and_are_not_counted() {
    let p = patched(&progs::unix(UnixHook::StreamConnect));
    let mut w = World::new(4);
    w.enrol_record(0x53, 3);
    let out = peer(&mut w, 0, &[1, 0x77], None);
    caller(&mut w, 0x53, &[]);
    assert_eq!(connect(&p, UnixHook::StreamConnect, &mut w, &out), 0);
    assert_eq!(all_record_counters(&w), [0; 4]);
    let d = patched(&progs::dev());
    assert!(open(&d, &mut w, 4, 0) && open(&d, &mut w, 136, 1));
    assert_eq!(all_record_counters(&w), [0; 4]);
}

/// A connect from outside into a record scope is no inbound count (that
/// number is about fenced sessions); into an enforcing scope it still is.
#[test]
fn connects_into_a_record_scope_are_not_inbound() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = patched(&progs::unix(hook));
        let mut w = rworld(4);
        let into_r = peer(&mut w, 0, &[1, SLICE1, SLICE2, SCOPE_R], None);
        let into_a = peer(&mut w, 1, &[1, SLICE1, SLICE2, SCOPE_A1], None);
        caller(&mut w, SCOPE_OUT, &[]);
        assert_eq!(connect(&p, hook, &mut w, &into_r), 0);
        assert_eq!(w.counter(COUNT_INBOUND), 0, "{hook:?}");
        assert_eq!(connect(&p, hook, &mut w, &into_a), 0);
        assert_eq!(w.counter(COUNT_INBOUND), 1, "{hook:?}");
        assert_eq!(all_record_counters(&w), [0; 4]);
    }
}

#[test]
fn dev_in_a_record_scope_allows_everything_and_counts_by_reason() {
    let p = patched(&progs::dev());
    let mut w = rworld(64);
    w.set_tag(7, AGENT_C);
    w.set_tag(8, AGENT_A);
    caller(&mut w, SCOPE_R, &[]);
    assert!(open(&p, &mut w, 136, 7), "own pty");
    assert!(open(&p, &mut w, 5, 0) && open(&p, &mut w, 1, 3), "plain devices");
    assert_eq!(all_record_counters(&w), [0; 4], "allowed opens are no would-refuse");
    for n in [8u32, 9, 64, u32::MAX] {
        assert!(open(&p, &mut w, 136, n), "record: /dev/pts/{n} (another agent's, untagged, past the end)");
    }
    assert_eq!(w.counter(COUNT_REC_PTY_OPEN), 4);
    let refused_devices = [(4, 0), (5, 1), (7, 0), (2, 0), (3, 0), (204, 64), (229, 0), (137, 0), (143, 255)];
    for (maj, min) in refused_devices {
        assert!(open(&p, &mut w, maj, min), "record: char {maj}:{min}");
    }
    assert_eq!(w.counter(COUNT_REC_DEV), refused_devices.len() as u64);
    assert_eq!((w.counter(COUNT_REC_UNIX_CONN), w.counter(COUNT_REC_UNIX_SEND), w.counter(COUNT_DISAGREE)), (0, 0, 0));
    // An enforcing scope beside it: refused as before, nothing recorded.
    let before = all_record_counters(&w);
    caller(&mut w, SCOPE_A1, &[]);
    assert!(!open(&p, &mut w, 136, 7) && !open(&p, &mut w, 4, 0) && !open(&p, &mut w, 5, 1));
    assert!(open(&p, &mut w, 136, 8), "A's own pty");
    assert_eq!(all_record_counters(&w), before);
    // An opener in no enrolled scope (the program is only on enrolled
    // scopes, but a miss must never read as record).
    caller(&mut w, SCOPE_OUT, &[]);
    assert!(!open(&p, &mut w, 136, 7) && !open(&p, &mut w, 4, 0));
    assert_eq!(all_record_counters(&w), before);
}

#[test]
fn pty_new_tags_for_a_record_scopes_agent() {
    let p = patched(&progs::pty_new());
    let mut w = rworld(64);
    caller(&mut w, SCOPE_R, &[]);
    pty_ctx(&mut w, HOST_PTS, 11);
    assert_eq!(run(&p, &mut w), 0);
    assert_eq!(w.tag(11), AGENT_C);
}

/// The record split, made to always take the enforcing branch (a record
/// path that falls through to refuse).
fn bitten(p: &Program) -> Program {
    let mut b = p.clone();
    let mut n = 0;
    for (i, c) in p.comments.iter().enumerate() {
        if c == RECORD_SPLIT_COMMENT {
            assert_eq!(b.insns[i].code, JEQ_K);
            b.insns[i].code = JA;
            n += 1;
        }
    }
    assert!(n > 0, "{}: a record split to bite", p.name);
    b
}

/// The bite: with the record branch falling through to refuse, the
/// never-refuse rows go red (the static check and the interpreter rows
/// both see it), so those rows do test the record path.
#[test]
fn bite_a_record_branch_that_falls_through_to_refuse_turns_the_never_refuse_rows_red() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let good = progs::unix(hook);
        let bad = bitten(&good);
        // Static: from the split, a refusal is now reachable.
        let split = progs::record_entries(&good)[0] - 1;
        assert!(verify::exit_values(&bad.insns, split).unwrap().contains(&(ECONNREFUSED_NEG as i64)), "{}: the bite reaches a refusal", good.name);
        // Interpreter: the row that passes on the real program fails on the bitten one.
        let p = patched(&bad);
        let mut w = rworld(4);
        let outside = peer(&mut w, 0, &[1, 0x77], None);
        caller(&mut w, SCOPE_R, &[]);
        assert_eq!(connect(&p, hook, &mut w, &outside), ECONNREFUSED_NEG as i64, "{hook:?}: bitten, a record scope is refused");
        assert_eq!(w.counter(rec_counter(hook)), 0);
        assert_eq!(w.counter(COUNT_DISAGREE), 1, "and counted as a disagreement instead");
    }
    let good = progs::dev();
    let bad = bitten(&good);
    let p = patched(&bad);
    let mut w = rworld(64);
    caller(&mut w, SCOPE_R, &[]);
    assert!(!open(&p, &mut w, 4, 0), "bitten: the record scope's device open is refused");
    assert!(!open(&p, &mut w, 136, 9), "bitten: the record scope's pty open is refused");
    for e in progs::record_entries(&good) {
        assert!(verify::exit_values(&bad.insns, e - 1).unwrap().contains(&0), "k2b_dev: the bite reaches a refusal");
    }
}

#[test]
fn status_carries_the_record_counters_and_the_owners_record_off() {
    let s = Status {
        recorded: Recorded { unix_conn: 1, unix_send: 2, pty_open: 3, dev: 4 },
        record_enrolled: 5,
        owner_record_off: true,
        hook_checks_passed: 6,
        hook_checks_missing: 7,
        ..Status::default()
    };
    let j = serde_json::to_value(&s).unwrap();
    assert_eq!(j["recorded"], serde_json::json!({ "unix_conn": 1, "unix_send": 2, "pty_open": 3, "dev": 4 }), "{j}");
    assert_eq!((j["recordEnrolled"].as_u64(), j["ownerRecordOff"].as_bool()), (Some(5), Some(true)), "{j}");
    assert_eq!((j["hookChecksPassed"].as_u64(), j["hookChecksMissing"].as_u64()), (Some(6), Some(7)), "{j}");
    assert_eq!(serde_json::from_value::<Status>(j).unwrap(), s);
    // Always written, so the daemon can tell a protocol-26 helper's answer.
    let j = serde_json::to_value(Status::default()).unwrap();
    assert_eq!(j["ownerRecordOff"], false, "{j}");
    assert_eq!(j["recorded"]["dev"], 0, "{j}");
    // The camelCase spellings read too; an older answer reads as zeros and off.
    let r: Recorded = serde_json::from_value(serde_json::json!({ "unixConn": 9, "ptyOpen": 8 })).unwrap();
    assert_eq!((r.unix_conn, r.pty_open, r.unix_send, r.dev), (9, 8, 0, 0));
    let older = serde_json::json!({ "available": true, "on": true, "loaded": true, "enrolled": 1, "disagreements": 0, "inbound": 0, "pastEnd": 0, "ownerOff": false });
    let s: Status = serde_json::from_value(older).unwrap();
    assert!(!s.owner_record_off && s.recorded == Recorded::default() && s.record_enrolled == 0);
}

#[test]
fn record_on_parses_and_the_root_entries_are_not_verbs() {
    assert_eq!(BadgeVerb::parse(&["record-on"]), Some(BadgeVerb::RecordOn));
    assert_eq!(BadgeVerb::parse(&["record-on", "now"]), None);
    assert!(!BadgeVerb::RecordOn.reads_only());
    assert_eq!(BadgeVerb::RecordOn.class(), crate::verbs::Class::Daemon);
    use crate::verbs::Verb;
    assert!(Verb::parse(&[ROOT_RECORD_OFF_ARG]).is_err(), "the root off is never a catalog verb (the daemon's sudo rule can't reach it)");
    assert!(Verb::parse(&[ROOT_UNLOAD_ARG]).is_err());
    assert_eq!((RECORD_MIN_PROTOCOL, RECORD_NAMESPACE), (26, "agentbadge-record"));
}

/// A jump to the next instruction: the split (or a miss) forced to fall
/// through, so the walk follows only the other side.
fn fall_through(p: &mut Program, at: usize) {
    p.insns[at] = Insn { code: JA, regs: 0, off: 0, imm: 0 };
}

/// The complement (the scientist's note 7): with every record split forced
/// to take the record side, the socket programs reach no refusing exit from
/// the start at all, and `k2b_dev` reaches one only through its
/// "not enrolled" miss in each record block (so it never refuses while the
/// record scope's entry is present: why the helper attaches after the entry
/// and detaches before it goes).
#[test]
fn with_the_record_bit_set_no_refusal_is_reachable_but_a_missing_entry() {
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let mut p = progs::unix(hook);
        for e in progs::record_entries(&p.clone()) {
            fall_through(&mut p, e - 1);
        }
        assert_eq!(verify::exit_values(&p.insns, 0).unwrap(), [0].into(), "{}: no refusal with the record bit set", p.name);
    }
    let mut p = progs::dev();
    let entries = progs::record_entries(&p.clone());
    for e in &entries {
        fall_through(&mut p, e - 1);
    }
    assert!(verify::exit_values(&p.insns, 0).unwrap().contains(&0), "k2b_dev: a refusal is still reachable (a missing entry)");
    for e in &entries {
        // split - 3: the miss of the record block's own lookup.
        let miss = e - 1 - 3;
        assert_eq!(p.comments[miss], "the opener's scope is not enrolled: refuse", "k2b_dev at {miss}");
        assert_eq!(p.insns[miss].code, JEQ_K);
        fall_through(&mut p, miss);
    }
    assert_eq!(verify::exit_values(&p.insns, 0).unwrap(), [1].into(), "k2b_dev: with its entry present, a record scope is never refused");
}

/// The own-id rule (the scientist's finding 2), on the programs: a
/// workspace's record scopes carry their own id, so its fenced session (the
/// enforcing id) is refused the sockets made in, and the ptys tagged for,
/// its open session, as any other agent's. (Why the helper never gives a
/// record scope the enforcing id: an equal id is allowed.)
#[test]
fn a_fenced_scope_is_refused_its_own_agents_record_scope_under_its_own_id() {
    const A_RECORD: u32 = 40;
    for hook in [UnixHook::StreamConnect, UnixHook::MaySend] {
        let p = patched(&progs::unix(hook));
        let mut w = world(4);
        w.enrol_record(SCOPE_R, A_RECORD);
        let made_in_open = peer(&mut w, 0, &[1, SLICE1, SLICE2, SCOPE_R], None);
        caller(&mut w, SCOPE_A1, &[]);
        assert_eq!(connect(&p, hook, &mut w, &made_in_open), ECONNREFUSED_NEG as i64, "{hook:?}: the fenced session to its own agent's open session");
        // The bite: had the record scope the enforcing id, the fenced
        // session would reach it.
        let mut w = world(4);
        w.enrol_record(SCOPE_R, AGENT_A);
        let made_in_open = peer(&mut w, 0, &[1, SLICE1, SLICE2, SCOPE_R], None);
        caller(&mut w, SCOPE_A1, &[]);
        assert_eq!(connect(&p, hook, &mut w, &made_in_open), 0, "{hook:?}: bite: a shared id would let it through");
    }
    let d = patched(&progs::dev());
    let mut w = world(64);
    w.enrol_record(SCOPE_R, A_RECORD);
    w.set_tag(12, A_RECORD);
    caller(&mut w, SCOPE_A1, &[]);
    assert!(!open(&d, &mut w, 136, 12), "the fenced session to its own agent's open session's pty");
    w.set_tag(12, AGENT_A);
    assert!(open(&d, &mut w, 136, 12), "bite: a shared id would let it through");
}

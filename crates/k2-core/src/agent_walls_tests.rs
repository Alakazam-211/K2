use super::*;

const WS: &str = "0f3c9a2e-1b2c-4d5e-8f90-1234567890ab";
const WS2: &str = "agent_two";
const H: u64 = 1_796_000_400; // an hour's first second

fn temp_store(name: &str) -> (PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("k2-walls-{name}-{}-{}", std::process::id(), now()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(FILE);
    (dir, Store::at(path))
}

fn seen<'a>(ws: &'a str, kind: Kind, what: &'a str) -> Seen<'a> {
    Seen { ws, kind, what }
}

fn file_text(s: &Store) -> String {
    std::fs::read_to_string(s.path()).unwrap_or_default()
}

#[test]
fn what_keeps_a_paths_shape_and_never_a_value() {
    assert_eq!(sanitize_what("/cli/agent/conf?token=abc&x=1"), "/cli/agent/conf");
    assert_eq!(sanitize_what("/cli/x#frag"), "/cli/x");
    // A 64-hex token or a uuid as a segment is folded.
    let tok = "a".repeat(64);
    assert_eq!(sanitize_what(&format!("/cli/hook/{tok}/x")), "/cli/hook/<id>/x");
    assert_eq!(sanitize_what(&format!("/v1/sessions/{WS}")), "/v1/sessions/<id>");
    assert_eq!(sanitize_what(&tok), "<id>");
    // Odd characters become '_'; newlines can't split a line.
    assert_eq!(sanitize_what("/cli/a\nb\"c"), "/cli/a_b_c");
    assert_eq!(sanitize_what(""), "-");
    assert_eq!(sanitize_what("?only=query"), "-");
    let long = format!("/{}", "ab/".repeat(200));
    assert!(sanitize_what(&long).len() <= WHAT_MAX);
    // A token after a word (a header's shape) is folded too.
    assert_eq!(sanitize_what(&format!("Bearer {tok}")), "Bearer <id>");
    // Short words stay.
    assert_eq!(sanitize_what("no root helper answer"), "no root helper answer");
}

#[test]
fn a_burst_is_one_first_line_and_counts_once_flushed() {
    let (dir, s) = temp_store("burst");
    for i in 0..500 {
        let n = s.note(seen(WS, Kind::OwnerToken, "/cli/whoami"), H + i).unwrap();
        assert_eq!(n.first_this_hour, i == 0, "only the first sighting is first (i={i})");
    }
    let before = file_text(&s);
    assert_eq!(before.lines().count(), 1, "one first line before the flush: {before}");
    assert!(before.contains(r#""t":"first""#));
    assert_eq!(s.summary().total, 500, "pending counts are in the summary");
    s.flush().unwrap();
    let after = file_text(&s);
    assert_eq!(after.lines().count(), 2, "{after}");
    assert!(after.contains(r#""n":500"#), "{after}");
    let sum = s.summary();
    assert_eq!(sum.total, 500, "flushed counts aren't counted twice");
    assert_eq!(sum.by_kind.get(&Kind::OwnerToken), Some(&500));
    assert_eq!(sum.top[0].what, "/cli/whoami");
    assert_eq!(sum.top[0].last_hour, H);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_hour_writes_the_last_hours_counts_and_a_new_first_line() {
    let (dir, s) = temp_store("hour");
    s.note(seen(WS, Kind::PassportTcp, "/cli/done"), H + 10).unwrap();
    s.note(seen(WS, Kind::PassportTcp, "/cli/done"), H + 20).unwrap();
    let n = s.note(seen(WS, Kind::PassportTcp, "/cli/done"), H + 3600 + 5).unwrap();
    assert!(n.first_this_hour, "a new hour's first sighting");
    let text = file_text(&s);
    let lines: Vec<Line> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(matches!(&lines[1], Line::Count { hour, n: 2, .. } if *hour == H), "{text}");
    assert!(matches!(&lines[2], Line::First { at, .. } if *at == H + 3605), "{text}");
    let sum = s.summary();
    assert_eq!(sum.total, 3);
    assert_eq!(sum.top[0].last_hour, H + 3600);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn totals_split_by_agent_and_kind() {
    let (dir, s) = temp_store("split");
    s.note(seen(WS, Kind::OwnerToken, "/cli/a"), H).unwrap();
    s.note(seen(WS, Kind::PassportPeer, "/cli/a"), H).unwrap();
    s.note_n(seen(WS2, Kind::KernelUnixConnect, "counter"), 7, H).unwrap();
    s.note_n(seen(WS2, Kind::KernelUnixConnect, "counter"), 0, H).unwrap();
    s.flush().unwrap();
    let sum = s.summary();
    assert_eq!(sum.total, 9);
    assert_eq!(sum.by_agent[WS].get(&Kind::OwnerToken), Some(&1));
    assert_eq!(sum.by_agent[WS].get(&Kind::PassportPeer), Some(&1));
    assert_eq!(sum.by_agent[WS2].get(&Kind::KernelUnixConnect), Some(&7));
    assert_eq!(sum.top[0].n, 7, "the largest row first");
    assert_eq!(sum.unreadable_lines, 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_bad_agent_id_counts_nothing_and_says_so() {
    let (dir, s) = temp_store("badws");
    for ws in ["", "../etc", "a b", &"x".repeat(65)] {
        let e = s.note(seen(ws, Kind::OwnerToken, "/cli/a"), H).expect_err(ws);
        assert!(e.contains("isn't an agent's workspace id"), "{e}");
    }
    assert_eq!(s.summary().total, 0);
    assert!(!s.path().exists(), "nothing written");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_file_never_holds_the_token_it_was_handed() {
    let (dir, s) = temp_store("token");
    let token = "k2tok_9f8e7d6c5b4a39281706f5e4d3c2b1a0ffeeddccbbaa99887766";
    s.note(seen(WS, Kind::OwnerToken, &format!("/cli/x?token={token}")), H).unwrap();
    s.note(seen(WS, Kind::OwnerToken, &format!("/cli/{token}")), H).unwrap();
    s.note(seen(WS, Kind::OwnerToken, &format!("Bearer {token}")), H).unwrap();
    s.flush().unwrap();
    let text = file_text(&s);
    assert!(!text.contains(token), "the token reached the file: {text}");
    assert!(!text.contains("9f8e7d6c5b4a"), "a piece of the token reached the file: {text}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn the_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, s) = temp_store("mode");
    s.note(seen(WS, Kind::Degraded, "no root helper answer"), H).unwrap();
    let mode = std::fs::metadata(s.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn at_the_cap_the_file_rotates_and_both_copies_count() {
    let (dir, s) = temp_store("rotate");
    // A live file already at the cap (lines of a count the summary reads).
    let line = serde_json::to_string(&Line::Count { v: 1, hour: H, ws: WS.into(), kind: Kind::OwnerToken, what: "/cli/old".into(), n: 1 }).unwrap() + "\n";
    let mut big = String::new();
    while (big.len() as u64) < MAX_BYTES {
        big.push_str(&line);
    }
    std::fs::write(s.path(), &big).unwrap();
    let old_lines = big.lines().count() as u64;
    s.note(seen(WS, Kind::OwnerToken, "/cli/new"), H).unwrap();
    assert!(s.rotated().exists(), "rotated to .1");
    assert_eq!(file_text(&s).lines().count(), 1, "a fresh live file");
    s.flush().unwrap();
    let sum = s.summary();
    assert_eq!(sum.total, old_lines + 1, "the older copy still counts");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_broken_line_is_counted_never_dropped_silently() {
    let (dir, s) = temp_store("broken");
    std::fs::write(s.path(), "{not json\n").unwrap();
    s.note(seen(WS, Kind::OwnerToken, "/cli/a"), H).unwrap();
    let sum = s.summary();
    assert_eq!(sum.unreadable_lines, 1);
    assert_eq!(sum.total, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn kinds_have_distinct_names_and_round_trip() {
    let names: std::collections::BTreeSet<&str> = Kind::ALL.iter().map(|k| k.as_str()).collect();
    assert_eq!(names.len(), Kind::ALL.len());
    for k in Kind::ALL {
        let v = serde_json::to_value(k).unwrap();
        assert_eq!(v.as_str(), Some(k.as_str()), "serde name = as_str");
        assert!(!k.words().is_empty());
    }
}

#[test]
fn the_mode_starts_off_and_the_daemon_sets_it() {
    // Process-wide; this is the only test that sets it.
    assert_eq!(mode(), Mode::Off);
    set_mode(Mode::Record, None);
    assert_eq!(mode(), Mode::Record);
    set_mode(Mode::Off, Some("no marker".into()));
    assert_eq!(why_off().as_deref(), Some("no marker"));
    set_mode(Mode::Off, None);
}

#[test]
fn a_record_enrolments_answer_reads_as_the_owners_line() {
    let earlier = "off: loaded by an earlier helper (record mode needs this helper's programs; they load at the next load)";
    assert_eq!(classify_record_answer(Some(earlier)), RecordEnrol::HelperUpdated);
    assert_eq!(record_line_for(&RecordEnrol::HelperUpdated).as_deref(), Some("Recording is off: the root helper was updated"));
    assert_eq!(classify_record_answer(Some("off: the checks aren't loaded")), RecordEnrol::Off("the checks aren't loaded".into()));
    assert_eq!(record_line_for(&RecordEnrol::Off("x".into())).as_deref(), Some("Recording is off: x"));
    assert_eq!(classify_record_answer(Some("added")), RecordEnrol::Added);
    assert_eq!(record_line_for(&RecordEnrol::Added), None);
    for none in [None, Some(""), Some("  ")] {
        assert!(matches!(classify_record_answer(none), RecordEnrol::Off(_)), "{none:?} isn't an enrolment");
    }
}

#[test]
fn record_mode_scopes_never_bring_the_enforcing_rules_on() {
    assert!(enforcing_scopes_from(true, Mode::Enforce));
    assert!(enforcing_scopes_from(true, Mode::Off), "placing before the mode is set: as before");
    assert!(!enforcing_scopes_from(true, Mode::Record), "record mode's scopes");
    for m in [Mode::Off, Mode::Record, Mode::Enforce] {
        assert!(!enforcing_scopes_from(false, m));
    }
}

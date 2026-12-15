//! OSC 7501 rev 0.4 record rules, parser limits and the live fence
//! (prd-osc7501-status-v3 §5 items 1, 2 and 4).

use super::*;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};

fn b64(s: &str) -> String {
    STANDARD.encode(s.as_bytes())
}

fn report(s: &str) -> Result<Report<'_>, Rejected> {
    parse_report(s.as_bytes())
}

fn apply(t: &mut Osc7501Table, s: &str, now: Instant) {
    let r = report(s).unwrap_or_else(|e| panic!("{s:?} should parse, got {e:?}"));
    t.apply(&r, now);
}

fn hint(state: OscHintState, kind: Option<OscBlockedKind>, progress: Option<u8>) -> Option<OscHint> {
    Some(OscHint { state, kind, progress })
}

fn frame(payload: &str) -> Vec<u8> {
    format!("\x1b]7501;{payload}\x07").into_bytes()
}

// ── Parser: pairs, keys, states ────────────────────────────────────────

#[test]
fn an_absent_id_is_the_root_and_a_present_one_must_be_valid() {
    assert_eq!(report("state=working").map(|r| r.id), Ok(None));
    assert_eq!(report("state=working:id=a/b").map(|r| r.id), Ok(Some(&b"a/b"[..])));
    // An empty or malformed id ignores the report (never the root).
    assert_eq!(report("state=clear:id="), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=a//b"), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=/a"), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=a/"), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=a,b"), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=a=b"), Err(Rejected::BadId));
}

#[test]
fn id_segments_allow_plus_and_hold_to_32_bytes_8_deep_128_total() {
    assert!(report("state=working:id=a+b.c_d-e").is_ok(), "+ is a segment byte");
    let seg32 = "a".repeat(32);
    assert!(report(&format!("state=working:id={seg32}")).is_ok());
    assert_eq!(report(&format!("state=working:id={}", "a".repeat(33))), Err(Rejected::Limit), "a 33-byte segment is refused");
    let eight = ["s"; 8].join("/");
    assert!(report(&format!("state=working:id={eight}")).is_ok());
    let nine = ["s"; 9].join("/");
    assert_eq!(report(&format!("state=working:id={nine}")), Err(Rejected::Limit));
    // 4 × 31 + 3 separators = 127; 4 × 32 + 3 = 131.
    let at = vec!["b".repeat(31); 4].join("/");
    assert_eq!(at.len(), 127);
    assert!(report(&format!("state=working:id={at}")).is_ok());
    let over = vec!["b".repeat(32); 4].join("/");
    assert_eq!(over.len(), 131);
    assert_eq!(report(&format!("state=working:id={over}")), Err(Rejected::Limit));
    // `:` separates pairs, so it can never be inside an id.
    assert_eq!(report("state=working:id=a:b").map(|r| r.id), Ok(Some(&b"a"[..])));
}

#[test]
fn pairs_are_trimmed_malformed_ones_skipped_unknown_ignored_last_wins() {
    let r = report(" state = working : progress = 40 ").expect("trimmed");
    assert_eq!((r.state, r.progress), (ReportState::Working, Some(40)));
    // No `=`, empty key, upper-case key, a value byte outside the set:
    // each pair is skipped, the rest still counts.
    let r = report("junk::=x:STATE=done:state=working:note=a b:progress=7").expect("skips");
    assert_eq!((r.state, r.progress), (ReportState::Working, Some(7)));
    let r = report("state=working:future=1:state=done").expect("last wins");
    assert_eq!(r.state, ReportState::Done);
    // A malformed later state does not undo an earlier good one.
    let r = report("state=working:state=do ne").expect("bad value skipped");
    assert_eq!(r.state, ReportState::Working);
}

#[test]
fn state_is_required_and_must_be_known() {
    assert_eq!(report("progress=3"), Err(Rejected::NoState));
    assert_eq!(report("state=paused"), Err(Rejected::NoState));
    assert_eq!(report(""), Err(Rejected::NoState));
    for s in ["idle", "working", "done", "blocked", "error", "clear"] {
        assert!(report(&format!("state={s}")).is_ok(), "{s}");
    }
}

#[test]
fn kind_and_progress_only_count_where_they_apply() {
    let r = report("state=blocked:kind=permission:progress=100").expect("ok");
    assert_eq!((r.kind, r.progress), (Some(OscBlockedKind::Permission), Some(100)));
    assert_eq!(report("state=blocked:kind=question").expect("ok").kind, Some(OscBlockedKind::Question));
    assert_eq!(report("state=blocked:kind=auth").expect("ok").kind, Some(OscBlockedKind::Auth));
    assert_eq!(report("state=blocked:kind=login").expect("ok").kind, None, "unknown kind is absent");
    assert_eq!(report("state=working:kind=permission").expect("ok").kind, None, "kind only with blocked");
    assert_eq!(report("state=done:progress=50").expect("ok").progress, None, "progress only with working/blocked");
    assert_eq!(report("state=working:progress=101").expect("ok").progress, None);
    assert_eq!(report("state=working:progress=-1").expect("ok").progress, None);
    assert_eq!(report("state=working:progress=4.5").expect("ok").progress, None);
    assert_eq!(report("state=working:progress=0").expect("ok").progress, Some(0));
}

// ── Parser: limits and text ────────────────────────────────────────────

#[test]
fn key_and_app_limits_refuse_the_report() {
    let k16 = "a".repeat(16);
    assert!(report(&format!("state=working:{k16}=1")).is_ok());
    assert_eq!(report(&format!("state=working:{}=1", "a".repeat(17))), Err(Rejected::Limit));
    assert!(report(&format!("state=working:app={}", "x".repeat(32))).is_ok());
    assert_eq!(report(&format!("state=working:app={}", "x".repeat(33))), Err(Rejected::Limit));
}

#[test]
fn title_and_msg_accept_padded_or_unpadded_base64_of_one_line_utf8() {
    let padded = b64("hi"); // "aGk="
    let unpadded = STANDARD_NO_PAD.encode("hi");
    assert_ne!(padded, unpadded);
    assert!(report(&format!("state=done:msg={padded}")).is_ok());
    assert!(report(&format!("state=done:msg={unpadded}")).is_ok());
    assert!(report(&format!("state=done:title={unpadded}")).is_ok());
    // The euro sign is E2 82 AC: a continuation byte in 0x80–0x9F is fine.
    assert!(report(&format!("state=done:msg={}", b64("costs 5 €"))).is_ok());
    assert!(report(&format!("state=done:msg={}", b64(""))).is_ok(), "an empty value is allowed");
}

#[test]
fn a_control_character_bad_base64_or_bad_utf8_refuses_the_report() {
    for text in ["two\nlines", "tab\there", "bell\u{7}", "del\u{7f}", "c1\u{85}", "c1\u{9f}"] {
        assert_eq!(report(&format!("state=done:msg={}", b64(text))), Err(Rejected::BadText), "{text:?}");
        assert_eq!(report(&format!("state=done:title={}", b64(text))), Err(Rejected::BadText), "{text:?}");
    }
    assert_eq!(report("state=done:msg=@@@@"), Err(Rejected::BadText), "a byte outside the value set is never base64");
    assert_eq!(report("state=done:msg=a"), Err(Rejected::BadText), "one base64 char decodes to nothing valid");
    let not_utf8 = STANDARD.encode([0xff, 0xfe, 0x41]);
    assert_eq!(report(&format!("state=done:msg={not_utf8}")), Err(Rejected::BadText));
}

#[test]
fn title_and_msg_size_limits_hold_encoded_and_decoded() {
    let title192 = "t".repeat(192);
    assert_eq!(b64(&title192).len(), 256);
    assert!(report(&format!("state=done:title={}", b64(&title192))).is_ok());
    assert_eq!(report(&format!("state=done:title={}", b64(&"t".repeat(193)))), Err(Rejected::Limit));
    let msg2048 = "m".repeat(2048);
    assert_eq!(b64(&msg2048).len(), 2732);
    assert!(report(&format!("state=done:msg={}", b64(&msg2048))).is_ok());
    assert_eq!(report(&format!("state=done:msg={}", b64(&"m".repeat(2049)))), Err(Rejected::Limit));
    // Over the decoded limit while under the encoded one (no padding).
    let over_decoded = STANDARD_NO_PAD.encode("m".repeat(2049));
    assert!(over_decoded.len() <= 2732);
    assert_eq!(report(&format!("state=done:msg={over_decoded}")), Err(Rejected::Limit));
}

#[test]
fn a_refused_report_changes_nothing() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked:kind=permission", now);
    let before = t.fold();
    for bad in [
        format!("state=clear:msg={}", b64("bad\n")),
        "state=clear:id=".to_string(),
        format!("state=clear:app={}", "x".repeat(33)),
    ] {
        assert!(report(&bad).is_err(), "{bad}");
    }
    assert_eq!(t.fold(), before);
    assert_eq!(t.len(), 1);
}

// ── Records ────────────────────────────────────────────────────────────

#[test]
fn a_report_replaces_its_whole_record() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=working:progress=40", now);
    assert_eq!(t.fold(), hint(OscHintState::Working, None, Some(40)));
    apply(&mut t, "state=working", now);
    assert_eq!(t.fold(), hint(OscHintState::Working, None, None), "an omitted progress is gone");
    assert_eq!(t.len(), 1);
}

#[test]
fn root_idle_keeps_a_blocked_child() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked:kind=question:id=worker", now);
    apply(&mut t, "state=idle", now);
    assert_eq!(t.len(), 2);
    assert_eq!(t.fold(), hint(OscHintState::Waiting, Some(OscBlockedKind::Question), None));
}

#[test]
fn an_empty_id_clear_leaves_a_blocked_child_alone() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked:id=a/b", now);
    assert_eq!(report("state=clear:id="), Err(Rejected::BadId));
    assert_eq!(t.fold(), hint(OscHintState::Waiting, None, None));
}

#[test]
fn clear_with_an_id_removes_its_subtree_and_refolds_the_rest() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=idle", now);
    apply(&mut t, "state=working:id=a", now);
    apply(&mut t, "state=blocked:id=a/b", now);
    apply(&mut t, "state=blocked:kind=auth:id=a/b/c", now);
    apply(&mut t, "state=done:id=a/d", now);
    apply(&mut t, "state=error:id=ab", now);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Waiting));
    apply(&mut t, "state=clear:id=a/b", now);
    assert_eq!(t.len(), 4, "a/b and a/b/c went; root, a, a/d and ab stay");
    assert_eq!(t.fold(), hint(OscHintState::Working, None, None), "a (working) is the top now");
    apply(&mut t, "state=clear:id=a", now);
    assert_eq!(t.len(), 2, "a and a/d went; ab is not under a");
    assert_eq!(t.fold(), hint(OscHintState::Error, None, None));
}

#[test]
fn clear_with_no_id_removes_every_record() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=working", now);
    apply(&mut t, "state=blocked:id=x", now);
    apply(&mut t, "state=clear", now);
    assert!(t.is_empty());
    assert_eq!(t.fold(), None);
}

#[test]
fn a_prompt_drops_working_and_blocked_and_keeps_done_error_idle() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=working", now);
    apply(&mut t, "state=blocked:id=b", now);
    apply(&mut t, "state=done:id=d", now);
    apply(&mut t, "state=error:id=e", now);
    apply(&mut t, "state=idle:id=i", now);
    t.prompt_start();
    assert_eq!(t.len(), 3);
    assert_eq!(t.fold(), hint(OscHintState::Error, None, None));
}

#[test]
fn the_fold_ranks_blocked_working_error_done_idle() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=idle:id=i", now);
    assert_eq!(t.fold(), None, "idle is no hint");
    apply(&mut t, "state=done:id=d", now);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Done));
    apply(&mut t, "state=error:id=e", now);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Error));
    apply(&mut t, "state=working:id=w", now);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Working));
    apply(&mut t, "state=blocked:id=b", now);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Waiting));
}

#[test]
fn at_capacity_a_new_record_evicts_the_least_recently_updated_root_included() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked", now); // root, oldest
    for i in 1..MAX_RECORDS {
        apply(&mut t, &format!("state=idle:id=r{i}"), now);
    }
    assert_eq!(t.len(), MAX_RECORDS);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Waiting));
    // Replacing an existing record evicts nothing.
    apply(&mut t, "state=idle:id=r7", now);
    assert_eq!(t.len(), MAX_RECORDS);
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Waiting), "the root survived a replacement");
    // A new record evicts the least recently updated: the root.
    apply(&mut t, "state=idle:id=new", now);
    assert_eq!(t.len(), MAX_RECORDS);
    assert_eq!(t.fold(), None, "the blocked root was evicted");
}

#[test]
fn show_time_hides_records_without_deleting_them_and_siblings_keep_them_hidden() {
    let t0 = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked:id=a", t0);
    assert_eq!(t.next_expiry(), Some(t0 + BUSY_SHOW_FOR));
    assert!(!t.hide_expired(t0 + BUSY_SHOW_FOR - Duration::from_secs(1)));
    assert!(t.hide_expired(t0 + BUSY_SHOW_FOR), "no new output needed");
    assert_eq!(t.fold(), None);
    assert_eq!(t.len(), 1, "hidden, still a record");
    // A sibling's update does not bring it back.
    apply(&mut t, "state=idle:id=b", t0 + BUSY_SHOW_FOR + Duration::from_secs(1));
    assert_eq!(t.fold(), None);
    // Its own new report does.
    apply(&mut t, "state=blocked:id=a", t0 + BUSY_SHOW_FOR + Duration::from_secs(2));
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Waiting));
}

#[test]
fn finished_records_show_five_minutes_and_a_keystroke_dismisses_them() {
    let t0 = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=done", t0);
    assert_eq!(t.next_expiry(), Some(t0 + FINISHED_SHOW_FOR));
    assert!(t.hide_expired(t0 + FINISHED_SHOW_FOR));
    assert_eq!(t.fold(), None);
    apply(&mut t, "state=error:id=x", t0);
    apply(&mut t, "state=working:id=w", t0);
    assert!(t.dismiss_finished());
    assert_eq!(t.fold().map(|h| h.state), Some(OscHintState::Working), "dismissal hides done/error only");
    assert_eq!(t.len(), 3);
    assert!(!t.dismiss_finished(), "nothing left to dismiss");
}

// ── Scanner ────────────────────────────────────────────────────────────

/// Every frame in `chunks`, with liveness (everything live).
fn scan_all(chunks: &[&[u8]]) -> Vec<(String, bool)> {
    let mut s = Scanner::new();
    let mut out = Vec::new();
    for c in chunks {
        s.feed(c, 0, &mut |ev, live| {
            let name = match ev {
                ScanEvent::Report(p) => format!("report:{}", String::from_utf8_lossy(p)),
                ScanEvent::Query => "query".into(),
                ScanEvent::PromptStart => "prompt".into(),
                ScanEvent::Ris => "ris".into(),
            };
            out.push((name, live));
        });
    }
    out
}

#[test]
fn frames_end_at_bel_or_st_and_survive_every_read_split() {
    let stream: &[u8] = b"x\x1b]7501;state=working\x07y\x1b]7501;state=done\x1b\\\x1b]133;A\x07\x1b]7501;?\x07\x1bc";
    let want: Vec<(String, bool)> = vec![
        ("report:state=working".into(), true),
        ("report:state=done".into(), true),
        ("prompt".into(), true),
        ("query".into(), true),
        ("ris".into(), true),
    ];
    assert_eq!(scan_all(&[stream]), want);
    for cut in 0..=stream.len() {
        assert_eq!(scan_all(&[&stream[..cut], &stream[cut..]]), want, "split at {cut}");
    }
    let bytes: Vec<&[u8]> = stream.chunks(1).collect();
    assert_eq!(scan_all(&bytes), want, "one byte per read");
}

#[test]
fn other_sequences_are_not_status_and_never_buffered() {
    // OSC 133 B/C/D, OSC 0 titles, CSI DECSTR and alt-screen, OSC 52.
    let big = format!("\x1b]52;c;{}\x07", "A".repeat(1 << 20));
    let mut s = Scanner::new();
    let mut n = 0;
    s.feed(b"\x1b]133;B\x07\x1b]133;D;0\x07\x1b]0;title\x07\x1b[!p\x1b[?1049h\x1b[?1049l", 0, &mut |_, _| n += 1);
    s.feed(big.as_bytes(), 0, &mut |_, _| n += 1);
    assert_eq!(n, 0);
    assert!(s.body.capacity() <= MAX_SEQUENCE, "a skipped OSC keeps nothing");
}

#[test]
fn a_frame_over_4096_bytes_from_osc_through_terminator_is_dropped() {
    // ESC ] 7501 ; = 7 bytes, BEL = 1.
    let fill = |n: usize| format!("state=working:pad={}", "a".repeat(n - "state=working:pad=".len()));
    let at_cap = format!("\x1b]7501;{}\x07", fill(MAX_SEQUENCE - 8));
    assert_eq!(at_cap.len(), MAX_SEQUENCE);
    assert_eq!(scan_all(&[at_cap.as_bytes()]).len(), 1, "exactly 4096 bytes is a frame");
    let over = format!("\x1b]7501;{}\x07", fill(MAX_SEQUENCE - 7));
    assert!(scan_all(&[over.as_bytes()]).is_empty(), "4097 bytes is dropped");
    // With ST the terminator is two bytes.
    let st_at_cap = format!("\x1b]7501;{}\x1b\\", fill(MAX_SEQUENCE - 9));
    assert_eq!(st_at_cap.len(), MAX_SEQUENCE);
    assert_eq!(scan_all(&[st_at_cap.as_bytes()]).len(), 1);
    // And the next frame still parses.
    let next = format!("{over}\x1b]7501;state=done\x07");
    assert_eq!(scan_all(&[next.as_bytes()]), vec![("report:state=done".to_string(), true)]);
}

#[test]
fn an_esc_that_is_not_st_abandons_the_osc_and_starts_a_new_escape() {
    assert_eq!(scan_all(&[&b"\x1b]7501;state=working\x1b]7501;state=done\x07"[..]]), vec![("report:state=done".to_string(), true)]);
    assert_eq!(scan_all(&[&b"\x1b]7501;state=working\x1bc"[..]]), vec![("ris".to_string(), true)]);
    assert!(scan_all(&[&b"\x1b]7501;state=working\x18\x07"[..]]).is_empty(), "CAN aborts");
    assert!(scan_all(&[&b"\x1b]7501;state=working\x1a\x07"[..]]).is_empty(), "SUB aborts");
}

#[test]
fn liveness_is_decided_at_the_frames_first_byte() {
    let f = frame("state=blocked");
    for cut in 0..f.len() {
        let mut s = Scanner::new();
        let mut got = Vec::new();
        // Everything before `cut` is fenced, from `cut` on is live.
        s.feed(&f[..cut], usize::MAX, &mut |_, live| got.push(live));
        s.feed(&f[cut..], 0, &mut |_, live| got.push(live));
        let want = cut == 0;
        assert_eq!(got, vec![want], "live boundary at {cut}");
    }
}

// ── The tap: live fence, generations, passive ──────────────────────────

fn tap(ready: bool, fence: u64) -> OscTap {
    OscTap::new(OscStatus::new(ready), fence)
}

#[test]
fn a_fresh_spawn_is_live_from_its_first_byte() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=working:progress=5"), false);
    assert_eq!(t.status().summary().hint, hint(OscHintState::Working, None, Some(5)));
}

#[test]
fn replayed_bytes_and_bytes_below_the_fence_never_count() {
    let mut t = tap(true, 100);
    let f = frame("state=blocked:kind=permission");
    t.feed(0, &f, true);
    assert_eq!(t.status().summary().hint, None, "replay");
    t.feed(50, &f, false);
    assert_eq!(t.status().summary().hint, None, "below the fence");
    // An ESC split exactly at the live boundary.
    let mut t = tap(true, 100);
    t.feed(99, &f[..1], false);
    t.feed(100, &f[1..], false);
    assert_eq!(t.status().summary().hint, None, "ESC before the fence, rest after");
    t.feed(100 + f.len() as u64 - 1, &frame("state=working"), false);
    assert_eq!(t.status().summary().hint, hint(OscHintState::Working, None, None), "the next frame is live");
}

#[test]
fn an_adopted_session_counts_nothing_before_it_is_ready() {
    let mut t = tap(false, 0);
    // A blocked child before the row is restored, then a live idle root.
    t.feed(0, &frame("state=blocked:id=child"), false);
    t.status().mark_ready();
    t.feed(100, &frame("state=idle"), false);
    assert_eq!(t.status().summary().hint, None, "the pre-restore child never leaks through a refold");
    assert_eq!(t.status().records(), 1, "only the live root is held");
}

#[test]
fn a_frame_started_before_ready_stays_dropped() {
    let mut t = tap(false, 0);
    let f = frame("state=working");
    t.feed(0, &f[..3], false);
    t.status().mark_ready();
    t.feed(3, &f[3..], false);
    assert_eq!(t.status().summary().hint, None);
}

#[test]
fn every_reattach_fences_its_backlog_and_bumps_the_generation() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=working"), false);
    let before = t.status().summary();
    assert_eq!(before.hint.map(|h| h.state), Some(OscHintState::Working));
    // Post-exec reattach at the next unread byte (no loss): backlog up to
    // its end is fenced; the records stay.
    t.reattach(false, 500);
    let after = t.status().summary();
    assert!(after.gen > before.gen);
    assert_eq!(after.hint, before.hint);
    // A blocked report in that backlog is discarded with no effect: the
    // live record stays, nothing is published.
    t.feed(300, &frame("state=blocked:kind=permission"), false);
    assert_eq!(t.status().summary(), after);
    assert_eq!(t.status().records(), 1);
    // Live bytes after the backlog count again.
    t.feed(500, &frame("state=done:id=d"), false);
    assert_eq!(t.status().summary().hint, hint(OscHintState::Working, None, None));
    assert_eq!(t.status().records(), 2);
}

#[test]
fn a_gap_clears_every_record_and_its_backlog_is_fenced() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=blocked"), false);
    t.reattach(true, 9000);
    assert_eq!(t.status().summary().hint, None);
    assert_eq!(t.status().records(), 0);
    t.feed(8000, &frame("state=blocked"), false);
    assert_eq!(t.status().summary().hint, None, "the overrun's backlog is fenced");
}

#[test]
fn a_frame_in_flight_at_a_reattach_is_dropped() {
    let mut t = tap(true, 0);
    let f = frame("state=working");
    t.feed(0, &f[..5], false);
    t.reattach(false, 5);
    t.feed(5, &f[5..], false);
    assert_eq!(t.status().summary().hint, None);
}

#[test]
fn close_clears_the_hint_and_nothing_counts_after_it() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=blocked"), false);
    let gen = t.status().summary().gen;
    t.close();
    let s = t.status().summary();
    assert_eq!(s.hint, None);
    assert!(s.gen > gen);
    t.feed(100, &frame("state=working"), false);
    assert_eq!(t.status().summary().hint, None, "late output after exit never shows");
    t.close(); // idempotent
}

#[test]
fn a_query_changes_nothing_and_is_never_answered() {
    let mut t = tap(true, 0);
    let rx = t.status().subscribe();
    t.feed(0, b"\x1b]7501;?\x07\x1b[c", false);
    assert!(!rx.has_changed().expect("sender alive"), "no summary change from a query");
    assert_eq!(t.status().summary().hint, None);
    // The tap has no way to write to the program at all: it holds no
    // input sender (passive by construction).
}

#[test]
fn a_flood_ending_in_clear_leaves_the_latest_value_clear() {
    let mut t = tap(true, 0);
    let rx = t.status().subscribe();
    let mut pos = 0u64;
    for i in 0..5000 {
        let f = frame(&format!("state=working:progress={}", i % 101));
        t.feed(pos, &f, false);
        pos += f.len() as u64;
    }
    t.feed(pos, &frame("state=clear"), false);
    assert_eq!(rx.borrow().hint, None, "the final clear is what a reader sees");
}

#[test]
fn expiry_and_dismissal_publish_without_new_output() {
    let t0 = Instant::now();
    let st = OscStatus::new(true);
    st.apply(ScanEvent::Report(b"state=done"), t0);
    assert_eq!(st.summary().hint.map(|h| h.state), Some(OscHintState::Done));
    assert_eq!(st.summary().next_expiry, Some(t0 + FINISHED_SHOW_FOR));
    st.expire(t0 + FINISHED_SHOW_FOR);
    assert_eq!(st.summary().hint, None, "quiet expiry");
    assert_eq!(st.summary().next_expiry, None);

    st.apply(ScanEvent::Report(b"state=error:id=x"), t0);
    assert_eq!(st.summary().hint.map(|h| h.state), Some(OscHintState::Error));
    st.dismiss_finished(t0);
    assert_eq!(st.summary().hint, None, "dismissed by a keystroke");
    assert_eq!(st.records(), 2, "hidden records stay records");
}

#[test]
fn ris_clears_and_decstr_or_alt_screen_keep_the_records() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=blocked"), false);
    t.feed(100, b"\x1b[!p\x1b[?1049h\x1b[?1049l\x1b[?47h", false);
    assert_eq!(t.status().summary().hint.map(|h| h.state), Some(OscHintState::Waiting));
    t.feed(200, b"\x1bc", false);
    assert_eq!(t.status().summary().hint, None);
    assert_eq!(t.status().records(), 0);
}

#[test]
fn free_text_and_ids_are_never_kept() {
    let canary = "CANARY-7f3e9b";
    let mut t = tap(true, 0);
    t.feed(
        0,
        &frame(&format!("state=blocked:kind=permission:id={canary}:app={canary}:title={}:msg={}", b64(canary), b64(canary))),
        false,
    );
    let s = t.status().summary();
    assert_eq!(s.hint.map(|h| h.state), Some(OscHintState::Waiting));
    let json = s.hint.map(|h| h.to_json()).expect("hint").to_string();
    assert!(!json.contains(canary), "{json}");
    assert!(!format!("{s:?}").contains(canary));
    assert!(t.scanner.body.is_empty(), "the frame's bytes are dropped once it is applied");
}

#[test]
fn hint_json_is_state_with_optional_kind_and_progress() {
    let h = OscHint { state: OscHintState::Waiting, kind: Some(OscBlockedKind::Auth), progress: Some(30) };
    assert_eq!(h.to_json(), serde_json::json!({ "state": "waiting", "kind": "auth", "progress": 30 }));
    let h = OscHint { state: OscHintState::Working, kind: None, progress: None };
    assert_eq!(h.to_json(), serde_json::json!({ "state": "working" }));
}

// ── Review fixes (0.47.6 K1) ───────────────────────────────────────────

/// A present `id` with a byte outside the value set refuses the report:
/// it never falls back to the root (a root clear would wipe everything).
#[test]
fn a_malformed_id_with_bad_bytes_refuses_the_report() {
    assert_eq!(report("state=clear:id=foo bar"), Err(Rejected::BadId));
    assert_eq!(report("state=clear:id=a@b"), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=a@b"), Err(Rejected::BadId));
    assert_eq!(report("state=working:id=worker#1"), Err(Rejected::BadId));
    // A later valid id wins over an earlier bad one (last repeated key).
    assert_eq!(report("state=working:id=a@b:id=ok").map(|r| r.id), Ok(Some(&b"ok"[..])));
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked:id=child", now);
    assert!(report("state=clear:id=foo bar").is_err());
    assert_eq!(t.len(), 1, "the blocked child is untouched");
}

#[test]
fn app_title_or_msg_with_bytes_outside_the_value_set_refuse_the_report() {
    assert_eq!(report("state=working:app=my app"), Err(Rejected::BadText));
    assert_eq!(report("state=working:app=a@b"), Err(Rejected::BadText));
    assert_eq!(report("state=working:title=a b"), Err(Rejected::BadText));
    assert_eq!(report("state=working:msg=x!y"), Err(Rejected::BadText));
    // A bad byte in state, kind, progress or an unknown key is a skipped pair.
    assert_eq!(report("state=working:kind=per mission").map(|r| r.state), Ok(ReportState::Working));
    assert_eq!(report("state=working:progress=4 0").map(|r| r.progress), Ok(None));
    assert_eq!(report("state=working:future=a b").map(|r| r.state), Ok(ReportState::Working));
}

#[test]
fn the_id_total_limit_is_128_bytes_exactly() {
    // 31+1+31+1+31+1+32 = 128; one more byte in the last segment is 129.
    let at = format!("{}/{}/{}/{}", "a".repeat(31), "b".repeat(31), "c".repeat(31), "d".repeat(32));
    assert_eq!(at.len(), 128);
    assert!(report(&format!("state=working:id={at}")).is_ok());
    let over = format!("{}/{}/{}/{}/e", "a".repeat(31), "b".repeat(31), "c".repeat(31), "d".repeat(31));
    assert_eq!(over.len(), 129);
    assert_eq!(report(&format!("state=working:id={over}")), Err(Rejected::Limit));
}

#[test]
fn an_st_terminated_frame_of_4097_bytes_is_dropped() {
    let fill = |n: usize| format!("state=working:pad={}", "a".repeat(n - "state=working:pad=".len()));
    let over = format!("\x1b]7501;{}\x1b\\", fill(MAX_SEQUENCE - 8));
    assert_eq!(over.len(), MAX_SEQUENCE + 1);
    assert!(scan_all(&[over.as_bytes()]).is_empty());
}

#[test]
fn records_of_the_same_state_fold_to_the_most_recently_updated() {
    let now = Instant::now();
    let mut t = Osc7501Table::new();
    apply(&mut t, "state=blocked:kind=auth:id=a", now);
    apply(&mut t, "state=blocked:kind=question:id=b", now);
    assert_eq!(t.fold().and_then(|h| h.kind), Some(OscBlockedKind::Question));
    apply(&mut t, "state=blocked:kind=permission:id=a", now);
    assert_eq!(t.fold().and_then(|h| h.kind), Some(OscBlockedKind::Permission));
}

#[test]
fn an_aborted_osc_leaves_no_bytes_behind() {
    for abort in [&b"\x18"[..], &b"\x1a"[..], &b"\x1b["[..]] {
        let mut s = Scanner::new();
        let mut n = 0;
        s.feed(b"\x1b]7501;state=working:msg=c2VjcmV0", 0, &mut |_, _| n += 1);
        assert!(!s.body.is_empty());
        s.feed(abort, 0, &mut |_, _| n += 1);
        assert!(s.body.is_empty(), "{abort:?}");
        assert_eq!(n, 0);
    }
}

/// One read that straddles a reattach fence: a report below the fence is
/// discarded (what was there stays), a report after it in the same read
/// still counts.
#[test]
fn a_read_straddling_the_fence_keeps_the_live_report_after_it() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=done:id=old"), false);
    assert_eq!(t.status().records(), 1);
    t.reattach(false, 1000);
    let fenced = frame("state=blocked:id=backlog");
    let pad = vec![b'.'; 1000 - 900 - fenced.len()];
    let live = frame("state=working:progress=3");
    let mut chunk = fenced.clone();
    chunk.extend_from_slice(&pad);
    chunk.extend_from_slice(&live);
    // The chunk starts at 900: the fenced frame and the padding end exactly
    // at 1000, the live frame starts there.
    t.feed(900, &chunk, false);
    assert_eq!(t.status().summary().hint, hint(OscHintState::Working, None, Some(3)));
    assert_eq!(t.status().records(), 2, "the old record stays, the backlog's never came, the live one counts");
}

/// A contiguous reattach (nothing lost): nothing in the backlog changes a
/// record or publishes, whatever it holds: a valid report, a malformed
/// clear, a root clear, a prompt, a reset, a frame split across reads and
/// a frame that starts in the backlog and ends after the fence.
#[test]
fn a_contiguous_backlog_never_changes_live_records() {
    let mut t = tap(true, 0);
    t.feed(0, &frame("state=done:id=keep"), false);
    t.feed(100, &frame("state=error:id=also"), false);
    t.reattach(false, 10_000);
    let before = t.status().summary();
    let mut backlog = Vec::new();
    backlog.extend_from_slice(&frame("state=blocked:kind=auth"));
    backlog.extend_from_slice(&frame("state=clear:id="));
    backlog.extend_from_slice(&frame("state=clear:id=keep"));
    backlog.extend_from_slice(&frame("state=clear"));
    backlog.extend_from_slice(b"\x1b]133;A\x07");
    backlog.extend_from_slice(b"\x1bc");
    let split = frame("state=clear:id=also");
    let mut pos = 1_000u64;
    t.feed(pos, &backlog, false);
    pos += backlog.len() as u64;
    t.feed(pos, &split[..6], false);
    pos += 6;
    t.feed(pos, &split[6..], false);
    pos += (split.len() - 6) as u64;
    // A frame whose ESC is the last fenced byte.
    let straddle = frame("state=clear");
    let start = 10_000 - 1;
    t.feed(start, &straddle, false);
    assert!(pos < start);
    assert_eq!(t.status().summary(), before, "no publish from the backlog");
    assert_eq!(t.status().records(), 2, "both live records stay");
    assert_eq!(t.status().summary().hint, hint(OscHintState::Error, None, None));
}

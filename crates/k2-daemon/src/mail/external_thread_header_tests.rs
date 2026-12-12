//! Thread headers from another sender's message (In-Reply-To, References)
//! are written raw: a line break in one is refused, on the linked SMTP send
//! (3be9421ad1) and in a reply draft (0.47.5). Moved out of external.rs's
//! test module to keep that file under the size ratchet.

use super::tests::test_inbox;
use super::*;

/// A source message's Message-ID can carry a bare CR (mail-parser keeps
/// it between the angle brackets): the linked SMTP send writes the
/// thread headers raw, so it refuses a line break in either one rather
/// than put a smuggled header line on the wire.
#[test]
fn linked_send_refuses_a_line_break_in_a_thread_header() {
    let inbox = test_inbox("X1", "p1", "alice@example.com");
    let to = vec![MailAddr { name: None, email: "pat@dest.example".to_string() }];
    let src = b"From: a@b.example\r\nMessage-ID: <a@b\rBcc: attacker@evil.example>\r\nSubject: hi\r\n\r\nbody\r\n";
    let parsed = draft_source_from_raw(src).expect("parses");
    let mid = parsed.message_id.expect("the id survives parsing");
    assert!(mid.contains('\r'), "the parser kept the bare CR: {mid:?}");
    for (irt, refs) in [
        (Some(mid.as_str()), None),
        (None, Some(mid.as_str())),
        (Some("<a@b>"), Some("<a@b>\n<c@d>")),
        (Some("<a@b>\r\n <c@d>"), None),
    ] {
        let err = compose_outgoing_rfc822(
            &inbox, &to, &[], "Re: hi", "ok", "Thu, 09 Jul 2026 08:00:00 +0000",
            "<mid-1@example.com>", irt, refs,
        )
        .expect_err("a line break in a thread header is refused");
        assert_eq!(err, "a thread header can't hold a line break");
    }
    // Clean ids still compose, unchanged.
    let raw = compose_outgoing_rfc822(
        &inbox, &to, &[], "Re: hi", "ok", "Thu, 09 Jul 2026 08:00:00 +0000",
        "<mid-1@example.com>", Some("<a@b>"), Some("<z@y> <a@b>"),
    )
    .expect("clean thread headers compose");
    let text = String::from_utf8(raw).unwrap();
    assert!(text.contains("\r\nIn-Reply-To: <a@b>\r\n"), "{text}");
    assert!(text.contains("\r\nReferences: <z@y> <a@b>\r\n"), "{text}");
}

/// The reply draft writes the source's Message-ID (In-Reply-To) and
/// References raw: a bare CR mail-parser kept inside the id, or a line
/// break in References, is refused rather than saved as a smuggled
/// header line in the person's Drafts.
#[test]
fn reply_draft_refuses_a_line_break_in_the_source_message_id() {
    let inbox = test_inbox("X1", "p1", "alice@example.com");
    let date = "Thu, 09 Jul 2026 08:00:00 +0000";
    let src_raw = b"From: a@b.example\r\nMessage-ID: <a@b\rBcc: attacker@evil.example>\r\nSubject: hi\r\n\r\nbody\r\n";
    let src = draft_source_from_raw(src_raw).expect("parses");
    assert!(src.message_id.as_deref().expect("the id survives parsing").contains('\r'), "{:?}", src.message_id);
    let err = compose_draft_rfc822(&inbox, &src, "ok", date, &[], "b1").expect_err("a CR in the Message-ID is refused");
    assert_eq!(err, "a thread header can't hold a line break");

    // A line break in References alone is refused too.
    let clean = draft_source_from_raw(b"From: a@b.example\r\nMessage-ID: <a@b>\r\nSubject: hi\r\n\r\nbody\r\n").expect("parses");
    for refs in ["<z@y>\n<c@d>", "<z@y>\r\nBcc: attacker@evil.example"] {
        let mut s = clean.clone();
        s.references = Some(refs.to_string());
        let err = compose_draft_rfc822(&inbox, &s, "ok", date, &[], "b1").expect_err("a line break in References is refused");
        assert_eq!(err, "a thread header can't hold a line break");
    }

    // A clean source still threads, unchanged.
    let raw = compose_draft_rfc822(&inbox, &clean, "ok", date, &[], "b1").expect("a clean source composes");
    let text = String::from_utf8(raw).unwrap();
    assert!(text.contains("\r\nIn-Reply-To: <a@b>\r\n"), "{text}");
    assert!(!text.contains("Bcc"), "{text}");
}

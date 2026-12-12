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

const DATE: &str = "Thu, 09 Jul 2026 08:00:00 +0000";

/// U+0000–U+001F, U+007F and U+0080–U+009F.
fn control_chars() -> Vec<char> {
    (0u32..=0x9f).filter_map(char::from_u32).filter(|c| c.is_control()).collect()
}

/// The header block holds only printable ASCII and CRLF line ends.
fn assert_clean_headers(raw: &[u8], what: &str) {
    let text = String::from_utf8_lossy(raw).into_owned();
    let end = text.find("\r\n\r\n").expect("a header block");
    let head = text[..end].replace("\r\n", "");
    assert!(head.bytes().all(|b| matches!(b, b' '..=b'~')), "{what}: {head:?}");
}

/// An outside sender's message whose subject and display name hold one
/// control character (in an encoded word, the way one survives transport):
/// the reply, the reply draft and an edited draft all write it encoded, and
/// it reads back as sent. CR and LF become a space; a name drops
/// a NUL and writes a tab as a space.
#[test]
fn a_reply_never_writes_a_raw_control_character_from_the_source_headers() {
    let inbox = test_inbox("X1", "p1", "rosita@example.com");
    let controls = control_chars();
    assert_eq!(controls.len(), 65);
    for c in controls {
        let what = format!("U+{:04X}", c as u32);
        let word = |s: String| format!("=?utf-8?b?{}?=", B64.encode(s));
        let raw_src = format!(
            "From: {} <pat@sender.example>\r\nMessage-ID: <m1@sender.example>\r\nSubject: {}\r\n\r\nbody\r\n",
            word(format!("Pat{c}Lee")),
            word(format!("Hi{c}there")),
        );
        let src = draft_source_from_raw(raw_src.as_bytes()).expect("parses");
        let from = src.reply_to.clone().expect("a sender");
        assert_eq!(src.subject, format!("Hi{c}there"), "{what} survives parsing");
        assert_eq!(from.name.as_deref(), Some(format!("Pat{c}Lee").as_str()), "{what} survives parsing");

        let subject = crate::mail::send::reply_subject(&src.subject);
        let to = [from];
        let (mid, refs) = (src.message_id.as_deref(), Some("<m1@sender.example>"));
        let sent = compose_outgoing_rfc822(&inbox, &to, &to, &subject, "ok", DATE, "<n1@example.com>", mid, refs);
        let draft = compose_draft_rfc822(&inbox, &src, "ok", DATE, &[], "b1");
        let edited = compose_threaded_draft_rfc822(&inbox, &to, &to, &to, &subject, "ok", mid, refs, DATE, "b1");
        let new = compose_new_draft_rfc822(&inbox, &to, &to, &to, &subject, "ok", DATE, &[], "b1");
        let shown = if matches!(c, '\r' | '\n') { ' ' } else { c };
        for (path, raw) in [("sent", sent), ("draft", draft), ("edited", edited), ("new", new)] {
            let raw = raw.expect("composes");
            let what = format!("{what} {path}");
            assert_clean_headers(&raw, &what);
            let back = MessageParser::default().parse(raw.as_slice()).expect("parses back");
            assert_eq!(back.subject(), Some(format!("Re: Hi{shown}there").as_str()), "{what}");
            let name = addr_list(back.to())[0].name.clone();
            assert_eq!(name, Some(format!("Pat{shown}Lee").replace('\0', "").replace('\t', " ")), "{what}");
        }
    }
}

/// Ordinary subjects and names are written exactly as before 0.47.5's
/// control-character fix: these are that version's bytes.
#[test]
fn ordinary_subjects_and_names_are_written_byte_for_byte_as_before() {
    let inbox = test_inbox("X1", "p1", "rosita@example.com");
    for (subject, line) in [
        ("Quarterly numbers", "Quarterly numbers"),
        ("  spaced  out ~!@#$%^&*()_+`{}|\\:\"<>? ", "  spaced  out ~!@#$%^&*()_+`{}|\\:\"<>? "),
        ("Re: Überweisung", "=?UTF-8?B?UmU6IMOcYmVyd2Vpc3VuZw==?="),
        ("Re: Launch 🚀 today", "=?UTF-8?B?UmU6IExhdW5jaCDwn5qAIHRvZGF5?="),
        ("Re: 日本語の件名", "=?UTF-8?B?UmU6IOaXpeacrOiqnuOBruS7tuWQjQ==?="),
        ("a\r\nb", "a  b"),
    ] {
        for (name, to_line) in [
            (None, "<pat@dest.example>"),
            (Some("Pat \"P\" Lee, Jr."), "\"Pat 'P' Lee, Jr.\" <pat@dest.example>"),
            (Some("Zoë Ålind"), "=?UTF-8?B?Wm/DqyDDhWxpbmQ=?= <pat@dest.example>"),
        ] {
            let to = [MailAddr { name: name.map(str::to_string), email: "pat@dest.example".into() }];
            let raw = compose_outgoing_rfc822(
                &inbox, &to, &[], subject, "ok", DATE, "<n1@example.com>", Some("<a@b>"), Some("<z@y> <a@b>"),
            )
            .expect("composes");
            let text = String::from_utf8(raw).expect("ASCII");
            let want = format!(
                "Date: {DATE}\r\nFrom: \"Rosita\" <rosita@example.com>\r\nTo: {to_line}\r\nSubject: {line}\r\n\
                 Message-ID: <n1@example.com>\r\nIn-Reply-To: <a@b>\r\nReferences: <z@y> <a@b>\r\nMIME-Version: 1.0\r\n"
            );
            assert!(text.starts_with(&want), "want {want:?}\n got {text:?}");
        }
    }
}

/// A control character inside a source's thread id is encoded; the clean ids
/// beside it still thread.
#[test]
fn a_control_character_in_a_thread_id_is_encoded_and_clean_ids_stay() {
    let inbox = test_inbox("X1", "p1", "rosita@example.com");
    let to = [MailAddr { name: None, email: "pat@dest.example".into() }];
    for c in control_chars().into_iter().filter(|c| !matches!(c, '\r' | '\n')) {
        let what = format!("U+{:04X}", c as u32);
        let raw_src = format!(
            "From: pat@sender.example\r\nReferences: <root@sender.example>\r\nMessage-ID: <m{c}1@sender.example>\r\nSubject: hi\r\n\r\nbody\r\n"
        );
        let src = draft_source_from_raw(raw_src.as_bytes()).expect("parses");
        let bad = src.message_id.clone().expect("an id");
        assert_eq!(bad, format!("<m{c}1@sender.example>"), "{what} survives parsing");
        let refs = format!("<root@sender.example> {bad}");
        let sent = compose_outgoing_rfc822(&inbox, &to, &[], "hi", "ok", DATE, "<n1@example.com>", Some(&bad), Some(&refs));
        let draft = compose_draft_rfc822(&inbox, &src, "ok", DATE, &[], "b1");
        let edited = compose_threaded_draft_rfc822(&inbox, &to, &[], &[], "hi", "ok", Some(&bad), Some(&refs), DATE, "b1");
        for raw in [sent, draft, edited] {
            let raw = raw.expect("composes");
            assert_clean_headers(&raw, &what);
            let text = String::from_utf8(raw).expect("ASCII");
            assert!(text.contains("\r\nReferences: <root@sender.example> =?UTF-8?B?"), "{what}: {text}");
        }
    }
}

/// A reply draft's To is the source's own address text: one holding a
/// control character (a bare CR too, which would end the line) is refused.
#[test]
fn a_reply_draft_refuses_a_control_character_in_the_source_address() {
    let inbox = test_inbox("X1", "p1", "rosita@example.com");
    for c in ['\r', '\u{b}', '\u{7f}', '\u{85}'] {
        let raw_src = format!("From: <pat@sender.example{c}Bcc:x@evil.example>\r\nMessage-ID: <a@b>\r\nSubject: hi\r\n\r\nbody\r\n");
        let src = draft_source_from_raw(raw_src.as_bytes()).expect("parses");
        let email = src.reply_to.clone().expect("a sender").email;
        assert!(email.contains(c), "the parser kept it: {email:?}");
        let err = compose_draft_rfc822(&inbox, &src, "ok", DATE, &[], "b1").expect_err("refused");
        assert_eq!(err, "an address can't hold a line break or another control character");
    }
}

/// A draft attachment's name and type never carry a raw control character.
#[test]
fn a_draft_attachment_name_holds_no_control_character() {
    let inbox = test_inbox("X1", "p1", "rosita@example.com");
    let to = [MailAddr { name: None, email: "pat@dest.example".into() }];
    for c in control_chars() {
        let att = Rfc822Attachment {
            filename: format!("no{c}tes.txt"),
            content_type: format!("text/{c}plain"),
            bytes: b"x".to_vec(),
        };
        let raw = compose_new_draft_rfc822(&inbox, &to, &[], &[], "hi", "ok", DATE, &[att], "b1").expect("composes");
        let text = String::from_utf8(raw).expect("UTF-8");
        assert!(text.contains("Content-Type: text/ plain; name=\"no tes.txt\"\r\n"), "{c:?}: {text:?}");
        assert!(text.contains("filename=\"no tes.txt\"\r\n"), "{c:?}: {text:?}");
        assert!(!text.replace("\r\n", "").contains(char::is_control), "{c:?}: {text:?}");
    }
}

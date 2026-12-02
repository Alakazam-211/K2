//! The email approval card's own words and hash (no Thread, no routes; the
//! routes end to end are in `overlay_routes/tests/send_card_tests.rs`).

use super::*;
use crate::mail::send::StoredAttachment;

fn msg() -> OutboundMessage {
    OutboundMessage {
        from_name: Some("Billing".into()),
        from: "bot@shop.example".into(),
        to: vec!["human@example.com".into()],
        cc: vec!["cc@example.com".into()],
        bcc: vec!["boss@shop.example".into()],
        policy_bcc: vec![],
        reply_to: vec![],
        subject: "Your invoice".into(),
        text_body: "Hello,\nsee https://evil.example/x and ![p](https://img.example/p.png)\n".into(),
        in_reply_to: None,
        references: None,
        reply_source: None,
        attachments: vec![],
        ephemeral: false,
        notify: None,
        forward_of: None,
        source_dmarc: None,
        source_check: None,
    }
}

fn file(sha: &str) -> StoredAttachment {
    StoredAttachment {
        filename: "invoice.pdf".into(),
        content_type: "application/pdf".into(),
        size: 1200,
        sha256: sha.into(),
        scanned: false,
        legacy_b64: None,
        bytes: None,
    }
}

/// Everything that changes what gets sent changes the hash: from, to, cc,
/// bcc (the agent's and the always-BCC rule's), Reply-To, subject, body,
/// each file's content hash, the send-after time (bite: drop any one from
/// `message_sha256`).
#[test]
fn the_hash_covers_everything_that_changes_what_gets_sent() {
    let base = message_sha256(&msg(), None);
    assert_eq!(base, message_sha256(&msg(), None), "the same message, the same hash");
    let mut changes: Vec<(&str, OutboundMessage, Option<i64>)> = Vec::new();
    let mut m = msg();
    m.from = "other@shop.example".into();
    changes.push(("from", m, None));
    let mut m = msg();
    m.from_name = Some("Someone else".into());
    changes.push(("from name", m, None));
    let mut m = msg();
    m.to.push("extra@example.com".into());
    changes.push(("to", m, None));
    let mut m = msg();
    m.cc.clear();
    changes.push(("cc", m, None));
    let mut m = msg();
    m.bcc.push("spy@example.com".into());
    changes.push(("bcc", m, None));
    let mut m = msg();
    m.policy_bcc.push("audit@shop.example".into());
    changes.push(("always-BCC", m, None));
    let mut m = msg();
    m.reply_to.push("elsewhere@example.com".into());
    changes.push(("Reply-To", m, None));
    let mut m = msg();
    m.subject.push('!');
    changes.push(("subject", m, None));
    let mut m = msg();
    m.text_body.push('x');
    changes.push(("body", m, None));
    changes.push(("send-after", msg(), Some(1_900_000_000)));
    for (what, m, after) in changes {
        assert_ne!(message_sha256(&m, after), base, "{what} must change the hash");
    }
    let mut a = msg();
    a.attachments.push(file(&"a".repeat(64)));
    let mut b = msg();
    b.attachments.push(file(&"b".repeat(64)));
    assert_ne!(message_sha256(&a, None), message_sha256(&b, None), "a file's content hash changes it (same name and size)");
}

/// The draft is in one fence no backtick run inside can close: links and
/// pictures in the body are text (bite: a fixed three-backtick fence).
#[test]
fn the_draft_sits_in_a_fence_nothing_inside_can_close() {
    let mut m = msg();
    m.text_body = "before\n````\n[click](https://evil.example)\n````\nafter".into();
    let p = prompt("billing", &m, None);
    let fence = "`````";
    assert!(p.contains(&format!("{fence}text\n")), "{p}");
    assert!(p.trim_end().ends_with(fence), "{p}");
    let inner = p.split(&format!("{fence}text\n")).nth(1).expect("fenced");
    assert!(inner.contains("[click](https://evil.example)"), "the body is all inside: {p}");
    assert!(p.starts_with("**billing wants to send this email.** billing wrote it"), "{p}");
    for line in ["From: Billing <bot@shop.example>", "To: human@example.com", "Cc: cc@example.com", "Bcc: boss@shop.example", "Subject: Your invoice"] {
        assert!(p.contains(line), "{line}: {p}");
    }
}

/// A header value can't start a new line in the draft (control characters
/// become spaces).
#[test]
fn a_header_value_stays_on_its_line() {
    let mut m = msg();
    m.subject = "Hi\nTo: someone@else.example".into();
    let p = prompt("billing", &m, None);
    assert!(p.contains("Subject: Hi To: someone@else.example"), "{p}");
    assert!(!p.contains("\nTo: someone@else.example"), "{p}");
}

/// Decided: the header and the decision, never the text (bite: keep the
/// body in `shrunk_prompt`).
#[test]
fn the_decided_card_keeps_no_text() {
    let p = shrunk_prompt("billing", &msg(), None, "approved by dana");
    assert!(p.starts_with("**billing's email: approved by dana.**"), "{p}");
    assert!(p.contains("Subject: Your invoice"), "{p}");
    assert!(!p.contains("Hello") && !p.contains("evil.example"), "no text: {p}");
}

/// The stored words carry no subject, text or address: they count the
/// recipients and point at Settings (the Steward's ruling: the draft never
/// reaches a viewer who can't approve it). Bite: put the draft back in
/// `stub_prompt` or `decided_stub`.
#[test]
fn the_stored_words_carry_no_draft() {
    let m = msg();
    let waiting = stub_prompt("billing", &m);
    assert_eq!(waiting, format!("An email from billing is waiting for approval (to 3 recipients, subject hidden). Open {SETTINGS}."));
    let decided = decided_stub("billing", &m, "approved by dana");
    assert_eq!(decided, "An email from billing to 3 recipients: approved by dana.");
    for text in [waiting, decided] {
        for leak in ["Your invoice", "Hello", "evil.example", "human@example.com", "cc@example.com", "boss@shop.example", "bot@shop.example"] {
            assert!(!text.contains(leak), "{leak}: {text}");
        }
    }
    let mut one = msg();
    one.cc.clear();
    one.bcc.clear();
    assert!(stub_prompt("billing", &one).contains("(to 1 recipient, subject hidden)"));
}

/// Characters a reader can't see are shown in the draft (direction
/// overrides, zero-width, control), in the body and the header; the body
/// is labelled. Bite: drop `visible`.
#[test]
fn hidden_characters_are_shown_in_the_draft() {
    let mut m = msg();
    m.text_body = "pay to\u{202E}evil\u{200B}x\u{0007}".into();
    m.subject = "Invoice\u{2066}".into();
    let p = prompt("billing", &m, None);
    assert!(p.contains("pay to[U+202E]evil[U+200B]x[U+0007]"), "{p}");
    assert!(p.contains("Subject: Invoice[U+2066]"), "{p}");
    assert!(p.contains("\nText:\n"), "the body is labelled: {p}");
    assert!(!p.contains('\u{202E}') && !p.contains('\u{200B}'), "{p}");
}

/// The reply threading fields are in the hash (a reply re-pointed at
/// another thread is another message).
#[test]
fn the_hash_covers_reply_threading() {
    let base = message_sha256(&msg(), None);
    let mut m = msg();
    m.in_reply_to = Some("<a@b>".into());
    assert_ne!(message_sha256(&m, None), base);
    let mut m = msg();
    m.references = Some("<a@b>".into());
    assert_ne!(message_sha256(&m, None), base);
    let mut m = msg();
    m.reply_source = Some("uid:7".into());
    assert_ne!(message_sha256(&m, None), base);
}

/// A long body is cut on the card, and the card says where the rest is.
#[test]
fn a_long_body_says_where_the_rest_is() {
    let mut m = msg();
    m.text_body = "x".repeat(BODY_SHOWN_MAX + 10);
    let p = prompt("billing", &m, None);
    assert!(p.contains(&format!("Only the first {BODY_SHOWN_MAX} characters are shown here")), "the cut is said");
    assert!(!p.contains(&"x".repeat(BODY_SHOWN_MAX + 1)), "the card carries at most the cap");
}

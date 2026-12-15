//! Regressions from the first reviews, through the public API. Each failed
//! before its fix.

use osc_5377::{
    parse_frame, Direction, Features, Message, PresenceReason, ProgramState, RateLimit, Verdict,
};

#[test]
fn replies_refuse_a_time_before_the_last_one_with_room_left() {
    let mut limit = RateLimit::replies();
    assert!(limit.try_acquire(5000));
    assert!(!limit.try_acquire(100), "a clock that went back");
    for t in [5001, 5002, 5003] {
        assert!(limit.try_acquire(t), "at {t}");
    }
    // Four in [5000, 5003]: the fifth waits for 6000.
    assert!(!limit.try_acquire(5004));
    assert!(!limit.try_acquire(5999));
    assert!(limit.try_acquire(6000));
}

#[test]
fn the_window_holds_at_the_end_of_time() {
    let mut limit = RateLimit::repaint();
    assert!(limit.try_acquire(u64::MAX - 1));
    assert!(!limit.try_acquire(u64::MAX));
    let mut replies = RateLimit::replies();
    for t in 0..4 {
        assert!(replies.try_acquire(u64::MAX - 10 + t));
    }
    assert!(!replies.try_acquire(u64::MAX));
}

fn presence_subscriber() -> ProgramState {
    let mut program = ProgramState::new();
    program.sent(&Message::Subscribe {
        features: Features::PRESENCE | Features::REPAINT | Features::ATTACHED,
        nonce: None,
    });
    let reply = Message::Subscribed {
        features: Features::ALL,
        nonce: None,
    };
    assert_eq!(program.receive(&reply), Verdict::Accepted);
    program
}

#[test]
fn a_program_refuses_a_message_the_parser_would_reject() {
    let mut program = presence_subscriber();
    let focused_nobody = Message::Presence {
        viewers: 0,
        active: true,
        pseq: 1,
        reason: Some(PresenceReason::Attach),
    };
    assert_ne!(program.receive(&focused_nobody), Verdict::Accepted);
    assert_eq!(program.presence(), None);
    let zero = Message::Repaint {
        rseq: 0,
        reason: None,
    };
    assert_ne!(program.receive(&zero), Verdict::Accepted);
    assert!(!program.take_repaint());
}

#[test]
fn an_unknown_reason_is_ignored() {
    assert_eq!(
        parse_frame(
            b"\x1b]5377;repaint:rseq=4:reason=later\x1b\\",
            Direction::ToProgram
        ),
        Ok(Message::Repaint {
            rseq: 4,
            reason: None
        })
    );
    assert_eq!(
        parse_frame(
            b"\x1b]5377;presence:viewers=2:active=1:pseq=7:reason=Wave.2\x1b\\",
            Direction::ToProgram
        ),
        Ok(Message::Presence {
            viewers: 2,
            active: true,
            pseq: 7,
            reason: None
        })
    );
}

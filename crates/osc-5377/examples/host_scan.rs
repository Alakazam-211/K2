//! A host's loop for one terminal, without real I/O: scan what the program
//! prints (replayed scrollback first, then live output), answer with
//! consent, and send notices through the rate-limited queue.
//!
//! The loop is the part a host copies. Its rules:
//! - answer and notify only with reader consent the host itself established;
//! - queue the first presence sample only when `presence` is granted;
//! - check consent and the subscription again when a notice is written, not
//!   only when it was queued;
//! - when the reader changes (exec, exit, a shell taking over), revoke
//!   consent, drop pending notices and reset the scanner. The rate limits
//!   keep their history.
//!
//! Run with `cargo run --example host_scan`; its tests run with
//! `cargo test --example host_scan`.

use osc_5377::{
    AttachEvent, Direction, Features, HostSession, Loss, Message, NoticeQueue, PresenceReason,
    Scanner,
};

/// One terminal's OSC 5377 state on the host.
struct Terminal {
    scanner: Scanner,
    session: HostSession,
    queue: NoticeQueue,
    viewers: u32,
    active: bool,
    pseq: u64,
}

impl Terminal {
    fn new(supported: Features) -> Terminal {
        Terminal {
            scanner: Scanner::new(Direction::ToHost),
            session: HostSession::new(supported),
            queue: NoticeQueue::new(),
            viewers: 0,
            active: false,
            pseq: 0,
        }
    }

    /// The host launched a program it knows speaks OSC 5377.
    fn reader_consents(&mut self) {
        self.session.grant_consent();
    }

    /// The program exec'd or exited, or a shell took over.
    /// Consent ends, pending notices go, and a frame the old reader left
    /// half-printed is dropped. The rate limits keep their history.
    fn reader_changed(&mut self) {
        self.session.revoke_consent();
        self.queue.clear();
        self.scanner.gap();
    }

    /// Queues the current viewer state as a new presence sample.
    fn queue_presence(&mut self, reason: Option<PresenceReason>) {
        self.pseq += 1;
        self.queue.push_granted(
            Message::Presence {
                viewers: self.viewers,
                active: self.active && self.viewers > 0,
                pseq: self.pseq,
                reason,
            },
            &self.session,
        );
    }

    /// Bytes the program printed; returns the replies to write to its input.
    fn program_output(&mut self, bytes: &[u8], live: bool, now_ms: u64) -> Vec<u8> {
        let mut found = Vec::new();
        self.scanner.feed(bytes, live, |frame| found.push(frame));
        let mut replies = Vec::new();
        for frame in found {
            let Ok(msg) = frame else {
                continue;
            };
            if let Some(reply) = self.session.receive(&msg, now_ms) {
                replies.extend(reply.to_vec().expect("replies are valid"));
                // The first sample goes out only when presence was just
                // granted, not on every reply.
                if let Message::Subscribed { features, .. } = reply {
                    if features.contains(Features::PRESENCE) {
                        self.queue_presence(Some(PresenceReason::Attach));
                    }
                }
            }
        }
        replies
    }

    /// The host's own viewers changed.
    fn viewers_changed(&mut self, viewers: u32, active: bool) {
        self.viewers = viewers;
        self.active = active;
        if self.session.may_send(Features::PRESENCE) {
            self.queue_presence(None);
        }
    }

    /// The host re-attached to the terminal.
    fn attached(&mut self, gen: u64, loss: Loss) {
        // Queued under the current grant (refused without one).
        self.queue.push_granted(
            Message::Attached {
                event: AttachEvent::Adopt,
                gen,
                loss,
                cols: 120,
                rows: 40,
            },
            &self.session,
        );
    }

    /// Notices that may be written at `now_ms`.
    fn flush(&mut self, now_ms: u64) -> Vec<u8> {
        let mut out = Vec::new();
        // Consent and the subscription are checked again here, at the
        // write, not only when the notice was queued.
        while let Some(notice) = self.queue.pop_permitted(now_ms, &self.session) {
            out.extend(notice.to_vec().expect("queued notices are valid"));
        }
        out
    }
}

fn show(what: &str, bytes: &[u8]) {
    if !bytes.is_empty() {
        println!("{what:>12}: {}", bytes.escape_ascii());
    }
}

fn main() {
    let mut term = Terminal::new(Features::ALL);
    term.viewers_changed(1, true);

    // 1. Scrollback replayed after a restart may hold an old subscribe: it
    //    is neither answered nor acted on, even with consent.
    term.reader_consents();
    let replay = b"$ my-tui\r\n\x1b]5377;subscribe:v=1:features=presence\x1b\\";
    show("replay", &term.program_output(replay, false, 0));
    // A gap between the replayed ring and the live stream.
    if let Some(cut) = term.scanner.gap() {
        println!("{:>12}: {cut}", "gap");
    }

    // 2. Live output in two reads that split a frame, then a forged
    //    presence the program printed (wrong direction: ignored).
    show(
        "reply",
        &term.program_output(
            b"\x1b]5377;subscribe:v=1:features=attached,presence,rep",
            true,
            0,
        ),
    );
    show(
        "reply",
        &term.program_output(
            b"aint:nonce=t1\x1b\\\x1b]5377;presence:viewers=9:active=1:pseq=1\x1b\\",
            true,
            10,
        ),
    );
    show("t=10ms", &term.flush(10));

    // 3. The host restarted under the program, and viewers come and go
    //    quickly: one attached, then presence spaced 150 ms apart.
    term.attached(2, Loss::Gap);
    term.viewers_changed(2, true);
    term.viewers_changed(0, false);
    show("t=20ms", &term.flush(20));
    show("t=160ms", &term.flush(160));

    // 4. The program exec'd something else: nothing more is written.
    term.reader_changed();
    term.viewers_changed(1, true);
    show("after exec", &term.flush(1000));
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUBSCRIBE_PRESENCE: &[u8] = b"\x1b]5377;subscribe:features=presence\x1b\\";

    fn has_presence(bytes: &[u8]) -> bool {
        bytes.windows(9).any(|w| w == b"presence:")
    }

    #[test]
    fn queued_presence_then_unsubscribe_writes_nothing() {
        let mut term = Terminal::new(Features::ALL);
        term.reader_consents();
        assert!(!term.program_output(SUBSCRIBE_PRESENCE, true, 0).is_empty());
        term.program_output(b"\x1b]5377;unsubscribe\x1b\\", true, 1);
        assert!(!has_presence(&term.flush(1)));
    }

    #[test]
    fn a_new_reader_never_gets_the_old_readers_notice() {
        let mut term = Terminal::new(Features::ALL);
        term.reader_consents();
        term.program_output(SUBSCRIBE_PRESENCE, true, 0);
        term.viewers_changed(3, true);
        term.reader_changed();
        // A different program, which asks for repaint only.
        term.reader_consents();
        term.program_output(b"\x1b]5377;subscribe:features=repaint\x1b\\", true, 500);
        assert!(!has_presence(&term.flush(500)));
    }

    #[test]
    fn a_query_while_subscribed_queues_no_presence() {
        let mut term = Terminal::new(Features::ALL);
        term.reader_consents();
        term.program_output(SUBSCRIBE_PRESENCE, true, 0);
        assert!(has_presence(&term.flush(0)));
        term.program_output(b"\x1b]5377;query\x1b\\", true, 300);
        assert!(!has_presence(&term.flush(300)));
    }

    #[test]
    fn a_partial_frame_from_the_old_reader_is_dropped() {
        let mut term = Terminal::new(Features::ALL);
        term.reader_consents();
        term.program_output(b"\x1b]5377;subscribe:features=pres", true, 0);
        term.reader_changed();
        term.reader_consents();
        // The rest of the old reader's frame must not complete a subscribe.
        assert!(term.program_output(b"ence\x1b\\", true, 1).is_empty());
        assert_eq!(term.session.subscribed(), Features::NONE);
    }
}

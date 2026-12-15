//! A host's loop for one terminal, without real I/O: scan what the program
//! prints (replayed scrollback first, then live output), answer with
//! consent, and send notices through the rate-limited queue.
//!
//! Run with `cargo run --example host_scan`.

use osc_5377::{
    AttachEvent, Direction, Features, HostSession, Loss, Message, NoticeQueue, PresenceReason,
    Scanner,
};

/// Bytes the host writes to the program's input.
fn write_to_program(what: &str, msg: &Message) {
    println!("{what:>10}: {:?}", msg.encoded());
}

fn main() {
    let mut scanner = Scanner::new(Direction::ToHost);
    let mut session = HostSession::new(Features::ALL);
    let mut queue = NoticeQueue::new();

    // 1. Scrollback replayed after a restart: it may hold an old subscribe,
    //    which must neither be answered nor subscribe anything.
    let replay = b"$ my-tui\r\n\x1b]5377;subscribe:v=1:features=presence\x1b\\";
    scanner.feed(replay, false, |frame| {
        println!("    replay: {frame:?}");
    });
    // A gap between the replayed ring and the live stream.
    if let Some(cut) = scanner.gap() {
        println!("       gap: {cut}");
    }

    // 2. The host launched this program itself and knows it speaks
    //    OSC 5377: that is its reader consent (not anything in the stream).
    session.grant_consent();

    // 3. Live output, in two reads that split a frame.
    let reads: [&[u8]; 2] = [
        b"\x1b]5377;subscribe:v=1:features=attached,presence,rep",
        b"aint:nonce=t1\x1b\\\x1b]5377;presence:viewers=9:active=1:pseq=1\x1b\\",
    ];
    for (i, read) in reads.iter().enumerate() {
        let now_ms = 10 * i as u64;
        let mut found = Vec::new();
        scanner.feed(read, true, |frame| found.push(frame));
        for frame in found {
            match frame {
                Ok(msg) => match session.receive(&msg, now_ms) {
                    Some(reply) => {
                        write_to_program("reply", &reply);
                        if session.may_send(Features::PRESENCE) {
                            queue.push(Message::Presence {
                                viewers: 1,
                                active: true,
                                pseq: 1,
                                reason: Some(PresenceReason::Attach),
                            });
                        }
                    }
                    None => println!("   ignored: {msg:?}"),
                },
                // A forged presence printed by the program, for example.
                Err(e) => println!("  rejected: {e}"),
            }
        }
    }

    // 4. The host restarted under the program: one attached, then the
    //    viewer count changes quickly; the queue coalesces and spaces them.
    if session.may_send(Features::ATTACHED) {
        queue.push(Message::Attached {
            event: AttachEvent::Adopt,
            gen: 2,
            loss: Loss::Gap,
            cols: 120,
            rows: 40,
        });
    }
    for (pseq, viewers) in [(2, 2), (3, 0)] {
        queue.push(Message::Presence {
            viewers,
            active: viewers > 0,
            pseq,
            reason: None,
        });
    }
    let mut now_ms = 20;
    while let Some(at) = queue.next_ready(now_ms) {
        now_ms = at;
        while let Some(notice) = queue.pop(now_ms) {
            write_to_program(&format!("t={now_ms}ms"), &notice);
        }
    }
}

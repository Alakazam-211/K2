//! Arbitrary bytes through the scanner. The first bytes of the input choose
//! the direction and where the reads split, which reads are replayed, and
//! where gaps fall; the rest is the stream.
//!
//! Checked: no panic; the outcome of the whole stream in one read equals
//! the outcome one byte at a time (when there are no gaps); every accepted
//! message has the scanner's direction, encodes within MAX_ENCODED_LEN and
//! parses back to itself; nothing fed as not live is ever accepted.
#![no_main]

use libfuzzer_sys::fuzz_target;
use osc_5377::{parse_frame, Direction, Error, Message, Scanner, MAX_ENCODED_LEN};

fn run(direction: Direction, reads: &[(&[u8], bool, bool)]) -> (Vec<Result<Message, Error>>, bool) {
    let mut scanner = Scanner::new(direction);
    let mut out = Vec::new();
    for &(bytes, live, gap_after) in reads {
        scanner.feed(bytes, live, |o| out.push(o));
        if gap_after {
            out.extend(scanner.gap().map(Err));
        }
    }
    (out, scanner.in_frame())
}

fuzz_target!(|data: &[u8]| {
    let Some((&control, rest)) = data.split_first() else {
        return;
    };
    let direction = if control & 1 == 0 {
        Direction::ToHost
    } else {
        Direction::ToProgram
    };
    let use_flags = control & 2 != 0;

    // Split the stream into reads using its own bytes as lengths.
    let mut reads = Vec::new();
    let mut stream = rest;
    let mut i = 0usize;
    while !stream.is_empty() {
        let step = usize::from(control >> 2).max(1) + i % 7;
        let n = step.min(stream.len());
        let (head, tail) = stream.split_at(n);
        let flags = head[0];
        let live = !use_flags || flags & 1 == 0;
        let gap = use_flags && flags & 0x80 != 0 && flags & 0x40 != 0;
        reads.push((head, live, gap));
        stream = tail;
        i += 1;
    }

    let (got, _) = run(direction, &reads);
    for o in got.iter().flatten() {
        assert_eq!(o.direction(), direction);
        let encoded = o.encoded().expect("an accepted message is valid");
        assert!(encoded.as_bytes().len() <= MAX_ENCODED_LEN);
        assert_eq!(parse_frame(encoded.as_bytes(), direction), Ok(*o));
    }
    if reads.iter().all(|&(_, live, _)| !live) {
        assert!(
            got.iter().all(Result::is_err),
            "a not-live frame was accepted"
        );
    }
    if reads.iter().all(|&(_, live, gap)| live && !gap) {
        let bytewise: Vec<(&[u8], bool, bool)> = rest.chunks(1).map(|b| (b, true, false)).collect();
        assert_eq!(
            run(direction, &bytewise),
            run(direction, &[(rest, true, false)])
        );
        assert_eq!(
            run(direction, &reads),
            run(direction, &[(rest, true, false)])
        );
    }
});

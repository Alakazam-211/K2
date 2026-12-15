//! Arbitrary bodies through the frame parser, in both directions and with
//! both terminators. Checked: no panic; an accepted message travels the
//! direction it was parsed for, re-encodes to a frame that parses back to
//! itself, and is never accepted from the other direction.
#![no_main]

use libfuzzer_sys::fuzz_target;
use osc_5377::{parse_body, parse_frame, Direction, Error, Terminator};

fuzz_target!(|data: &[u8]| {
    for direction in [Direction::ToHost, Direction::ToProgram] {
        for terminator in [Terminator::St, Terminator::Bel] {
            let Ok(msg) = parse_body(data, terminator, direction) else {
                continue;
            };
            // Accepted bodies fit the 1,024-byte cap with their framing.
            assert!(data.len() + 7 + terminator.as_bytes().len() <= osc_5377::MAX_FRAME_LEN);
            assert_eq!(msg.direction(), direction);
            let frame = msg.encoded().expect("an accepted message is valid");
            assert_eq!(parse_frame(frame.as_bytes(), direction), Ok(msg));
            let other = match direction {
                Direction::ToHost => Direction::ToProgram,
                Direction::ToProgram => Direction::ToHost,
            };
            assert_eq!(
                parse_frame(frame.as_bytes(), other),
                Err(Error::WrongDirection)
            );
        }
    }
    // The whole input as a frame: bounded by the cap, never a panic.
    if let Ok(msg) = parse_frame(data, Direction::ToHost) {
        assert!(data.len() <= osc_5377::MAX_FRAME_LEN);
        assert_eq!(msg.direction(), Direction::ToHost);
    }
});

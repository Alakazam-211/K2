//! The chunked Decoder agrees with the pure `read_frame` walk: the first
//! byte picks a chunk size, the rest is the stream. Same frames, or both
//! error.
#![no_main]
use k5_guest_proto::{read_frame, Decoder, GuestFrame, HELD_MAX};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&size, stream)) = data.split_first() else {
        return;
    };
    let chunk = 1 + size as usize;

    let mut whole = Vec::new();
    let mut at = 0;
    let whole_ok = loop {
        match read_frame::<GuestFrame>(&stream[at..]) {
            Ok(Some((f, used))) => {
                whole.push(f);
                at += used;
            }
            Ok(None) => break at == stream.len(),
            Err(_) => break false,
        }
    };

    let mut d = Decoder::<GuestFrame>::new();
    let mut parts = Vec::new();
    let mut ok = true;
    'outer: for c in stream.chunks(chunk) {
        if d.push(c).is_err() {
            ok = false;
            break;
        }
        // The memory cap is checked, not just documented (Steward, 12-03).
        assert!(d.held() <= HELD_MAX, "decoder holds {} bytes", d.held());
        loop {
            match d.next() {
                Ok(Some(f)) => parts.push(f),
                Ok(None) => break,
                Err(_) => {
                    ok = false;
                    break 'outer;
                }
            }
        }
    }
    let ok = ok && d.finish().is_ok();
    assert_eq!(ok, whole_ok);
    if ok {
        assert_eq!(parts, whole);
    }
});

//! The host-side entry point, exactly: any bytes from a guest.
#![no_main]
use k5_guest_proto::{check_guest_stream, Caps};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = check_guest_stream(data, Caps::default());
});

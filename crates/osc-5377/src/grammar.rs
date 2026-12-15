//! The byte-level grammar: limits and character classes (spec §2).

/// `ESC`.
pub(crate) const ESC: u8 = 0x1b;
/// `BEL`, accepted as a terminator on frames from the program.
pub(crate) const BEL: u8 = 0x07;
/// `CAN`: aborts a control string.
pub(crate) const CAN: u8 = 0x18;
/// `SUB`: aborts a control string.
pub(crate) const SUB: u8 = 0x1a;

/// Everything before the verb: `ESC ] 5377 ;`.
pub(crate) const PREFIX: &[u8] = b"\x1b]5377;";

/// The longest a whole frame may be, framing included (`ESC ] 5377 ;`, the
/// body and the terminator): 1,024 bytes.
pub const MAX_FRAME_LEN: usize = 1024;

/// The longest body a frame can hold: the cap less the prefix and the
/// shortest terminator (`BEL`). With `ESC \` the longest body is one byte
/// shorter.
pub const MAX_BODY_LEN: usize = MAX_FRAME_LEN - PREFIX.len() - 1;

/// The longest verb, in bytes.
pub const MAX_VERB_LEN: usize = 24;
/// The longest key, in bytes.
pub const MAX_KEY_LEN: usize = 32;
/// The longest value, in bytes.
pub const MAX_VALUE_LEN: usize = 64;
/// The longest nonce, in bytes.
pub const MAX_NONCE_LEN: usize = 32;

/// `verb` and `key`: `a-z 0-9 - _`.
pub(crate) const fn is_name_byte(b: u8) -> bool {
    matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_')
}

/// `value`: `A-Z a-z 0-9 . _ , / -`.
pub(crate) const fn is_value_byte(b: u8) -> bool {
    matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b',' | b'/' | b'-')
}

/// `nonce`: `A-Z a-z 0-9 . _ -`.
pub(crate) const fn is_nonce_byte(b: u8) -> bool {
    matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-')
}

/// Digits only, no sign, and no leading zero (except `0` itself).
pub(crate) fn is_canonical_decimal(value: &[u8]) -> bool {
    !value.is_empty()
        && value.iter().all(u8::is_ascii_digit)
        && (value.len() == 1 || value[0] != b'0')
}

/// A canonical unsigned decimal that fits a `u64`.
pub(crate) fn parse_decimal(value: &[u8]) -> Option<u64> {
    if !is_canonical_decimal(value) {
        return None;
    }
    value.iter().try_fold(0u64, |n, &b| {
        n.checked_mul(10)?.checked_add(u64::from(b - b'0'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_is_canonical_and_bounded() {
        assert_eq!(parse_decimal(b"0"), Some(0));
        assert_eq!(parse_decimal(b"1"), Some(1));
        assert_eq!(parse_decimal(b"18446744073709551615"), Some(u64::MAX));
        assert_eq!(parse_decimal(b"18446744073709551616"), None);
        assert_eq!(parse_decimal(b"01"), None);
        assert_eq!(parse_decimal(b"00"), None);
        assert_eq!(parse_decimal(b""), None);
        assert_eq!(parse_decimal(b"1a"), None);
        assert_eq!(parse_decimal(b"-1"), None);
    }

    #[test]
    fn body_limit_leaves_room_for_the_prefix_and_bel() {
        assert_eq!(PREFIX.len(), 7);
        assert_eq!(MAX_BODY_LEN, 1016);
    }
}

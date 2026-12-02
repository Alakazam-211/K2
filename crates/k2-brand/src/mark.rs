//! The brand mark: which brand a binary was built for, as bytes a release
//! reads without running it (`scripts/brand/check-brand-mark.py`).
//!
//! [`BRAND_MARK`] is `K5_BRAND_MARK=<brand id>`, then NULs to 32 bytes. A
//! program keeps it in its binary with [`keep`], one call at the top of
//! `main`. That is static data only: [`keep`] returns nothing, and a
//! helper program (ptyd, the node runtime, the App engine) never reads the
//! mark to decide anything (`scripts/brand/mark-static-gate.sh` holds them
//! to that). The daemon and the command line read it
//! ([`marked_brand_id`], through `k2_client::brand::session`) only to name
//! the brand in a header, an environment value or a warning line.

use crate::BRAND_ID;

/// What the mark's bytes start with; the id follows, up to the NUL.
pub const BRAND_MARK_PREFIX: &str = "K5_BRAND_MARK=";
const MARK_LEN: usize = 32;

/// The mark: [`BRAND_MARK_PREFIX`], this build's brand id, then NULs.
#[used]
pub static BRAND_MARK: [u8; MARK_LEN] = mark(BRAND_ID);

const fn mark(id: &str) -> [u8; MARK_LEN] {
    let prefix = BRAND_MARK_PREFIX.as_bytes();
    let id = id.as_bytes();
    assert!(
        prefix.len() + id.len() < MARK_LEN,
        "the brand id is too long for the brand mark"
    );
    let mut out = [0u8; MARK_LEN];
    let mut i = 0;
    while i < prefix.len() {
        out[i] = prefix[i];
        i += 1;
    }
    let mut j = 0;
    while j < id.len() {
        out[i + j] = id[j];
        j += 1;
    }
    out
}

/// Keeps the mark in this program's binary: the call takes its address,
/// so the linker can't drop it. Reads nothing, decides nothing.
#[inline(never)]
pub fn keep() {
    std::hint::black_box(&BRAND_MARK);
}

/// The brand id this binary carries, read from its mark.
pub fn marked_brand_id() -> &'static str {
    let mark: &'static [u8; MARK_LEN] = std::hint::black_box(&BRAND_MARK);
    let rest = &mark[BRAND_MARK_PREFIX.len()..];
    let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).unwrap_or("")
}

/// The brand id a binary's mark names, found in `bytes` (the caller reads
/// the file; this opens nothing and runs nothing). A mark is the whole
/// 32-byte block: [`BRAND_MARK_PREFIX`], an id of `[a-z0-9-]`, then only
/// NULs. Every such block must name the same id (bytes with two different
/// marks have none); the prefix alone, as a string in other data, doesn't
/// count. Anything malformed, cut short or absent gives `None`; there is
/// no default.
pub fn find_mark_in(bytes: &[u8]) -> Option<String> {
    let prefix = BRAND_MARK_PREFIX.as_bytes();
    let mut found: Option<&[u8]> = None;
    let mut from = 0;
    while let Some(off) = bytes[from..].windows(prefix.len()).position(|w| w == prefix) {
        let at = from + off;
        from = at + 1;
        let Some(block) = bytes.get(at..at + MARK_LEN) else { continue };
        let rest = &block[prefix.len()..];
        let id_len = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        let id = &rest[..id_len];
        let ok = !id.is_empty()
            && id_len < rest.len()
            && id.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            && rest[id_len..].iter().all(|b| *b == 0);
        if !ok {
            continue;
        }
        match found {
            None => found = Some(id),
            Some(prev) if prev == id => {}
            Some(_) => return None,
        }
    }
    found.and_then(|id| std::str::from_utf8(id).ok()).map(str::to_string)
}

/// For tests in other crates (the `test-support` feature, turned on only
/// by a dev-dependency): the 32-byte mark for `id`, so a test that needs a
/// program carrying a mark gets its bytes from here, not by spelling them.
/// Built at run time (the id goes through `black_box`), so no finished
/// mark sits in a test binary's own data.
#[cfg(any(test, feature = "test-support"))]
pub fn test_mark(id: &str) -> [u8; MARK_LEN] {
    mark(std::hint::black_box(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_holds_this_build_s_brand_id() {
        keep();
        assert_eq!(marked_brand_id(), BRAND_ID);
        let mut want = format!("K5_BRAND_MARK={BRAND_ID}").into_bytes();
        want.resize(MARK_LEN, 0);
        assert_eq!(BRAND_MARK.to_vec(), want);
        assert_eq!(&mark("ab")[..17], b"K5_BRAND_MARK=ab\0");
    }

    #[test]
    fn find_mark_in_reads_a_whole_block_and_nothing_else() {
        // A good id, between other bytes.
        let mut bin = b"junk K5_BRAND_MARK= more text k5 then".to_vec();
        bin.extend_from_slice(&test_mark("k5"));
        bin.extend_from_slice(b"tail");
        assert_eq!(find_mark_in(&bin).as_deref(), Some("k5"));
        assert_eq!(find_mark_in(&test_mark("my-brand2")).as_deref(), Some("my-brand2"));
        // The same id twice is still that id.
        let mut twice = bin.clone();
        twice.extend_from_slice(&test_mark("k5"));
        assert_eq!(find_mark_in(&twice).as_deref(), Some("k5"));
        // Absent: no prefix, or no bytes at all.
        assert_eq!(find_mark_in(b"no mark here at all, not one"), None);
        assert_eq!(find_mark_in(b""), None);
        // The bare prefix (a string elsewhere) is not a mark.
        assert_eq!(find_mark_in(b"K5_BRAND_MARK="), None);
        // Truncated: the block is cut short, in the id or in the NULs.
        assert_eq!(find_mark_in(b"K5_BRAND_MARK=k5"), None);
        assert_eq!(find_mark_in(&test_mark("k5")[..31]), None);
        // Malformed: no id, an id with other bytes, an id with no NUL
        // after it, other bytes in the padding.
        assert_eq!(find_mark_in(&test_mark("")), None);
        assert_eq!(find_mark_in(&test_mark("K5")), None);
        assert_eq!(find_mark_in(&test_mark("k_5")), None);
        assert_eq!(find_mark_in(&test_mark("k5 x")), None);
        let mut long = b"K5_BRAND_MARK=k5".to_vec();
        long.extend_from_slice(&[b'x'; 33]);
        assert_eq!(find_mark_in(&long), None);
        let mut full = test_mark("k5");
        full[14..].copy_from_slice(&[b'a'; 18]);
        assert_eq!(find_mark_in(&full), None);
        let mut dirty = test_mark("k5");
        dirty[20] = b'z';
        assert_eq!(find_mark_in(&dirty), None);
        // Two different marks: none.
        let mut two = bin.clone();
        two.extend_from_slice(&test_mark("xy"));
        assert_eq!(find_mark_in(&two), None);
        // A malformed block beside a good one doesn't hide the good one.
        let mut beside = dirty.to_vec();
        beside.extend_from_slice(&test_mark("k5"));
        assert_eq!(find_mark_in(&beside).as_deref(), Some("k5"));
    }

    #[test]
    fn test_mark_is_the_mark_s_own_bytes() {
        assert_eq!(test_mark(BRAND_ID), BRAND_MARK);
        assert_eq!(find_mark_in(&BRAND_MARK).as_deref(), Some(BRAND_ID));
    }
}

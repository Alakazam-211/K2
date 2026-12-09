//! Every refusal code through this crate's own API, one row per code: the same input gives the
//! same refusal ([`CadError`]: its code, offset, why and next step) as the reader gave before
//! the format reader stood alone, when it refused with the drawing model's error itself. The
//! container's refusals are read through `DwgDrawing::open`, the call a host makes, and through
//! `read_container`; the others through the function that refuses.

// the format reader's own test builders (container structure only; no drawing objects)
#[path = "../../dwg-format/tests/support/mod.rs"]
mod support;

use k2_mpc_cad_model::error::{Code, NOT_FOUND};
use k2_mpc_dwg::drawing::DwgDrawing;
use k2_mpc_dwg::error::{
    BAD_CONTAINER, BAD_STREAM, BAD_VALUE, ENCRYPTED, NOT_DWG, OVER_BOUND, TRUNCATED,
    UNSUPPORTED_VERSION,
};
use k2_mpc_dwg::frame::{self, Ver};
use k2_mpc_dwg::{lz77, read_container, read_section, CadError, Limits};

const DAMAGED: &str = "the file is damaged: open a copy the app that made it saves again";

fn want(code: Code, offset: Option<u64>, why: &str, next: &str) -> CadError {
    CadError {
        code,
        offset,
        why: why.into(),
        next: next.into(),
    }
}

/// `bytes` refused with `want` through both the container read and the drawing's open.
fn container_refuses(bytes: &[u8], limits: &Limits, want: &CadError, what: &str) {
    assert_eq!(
        read_container(bytes, limits).err().as_ref(),
        Some(want),
        "{what}: read_container"
    );
    assert_eq!(
        DwgDrawing::open(bytes, limits).err().as_ref(),
        Some(want),
        "{what}: DwgDrawing::open"
    );
}

/// A file of `len` bytes: the version stamp `stamp`, zeros after it.
fn stamped(stamp: &[u8; 6], len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    b[..6].copy_from_slice(stamp);
    b
}

#[test]
pub fn code_truncated() {
    container_refuses(
        &stamped(b"AC1018", 16),
        &Limits::default(),
        &want(
            TRUNCATED,
            None,
            "the file is shorter than its header",
            DAMAGED,
        ),
        "code_truncated",
    );
}

#[test]
pub fn code_bad_value() {
    // an object's size: a modular short whose every word says another follows
    let objects = [0xFFu8; 16];
    assert_eq!(
        frame::open(&objects, 0, Ver::R2004).err(),
        Some(want(
            BAD_VALUE,
            Some(8),
            "a modular short longer than four words",
            DAMAGED
        )),
        "code_bad_value: frame::open"
    );
}

#[test]
pub fn code_bad_stream() {
    // four literals, then a literal run where a match or the end must come
    let src = [0x01, b'A', b'B', b'C', b'D', 0x01, 0x41, 0x11];
    assert_eq!(
        lz77::decompress(&src, 64, &Limits::default()).err(),
        Some(want(
            BAD_STREAM,
            Some(5),
            "opcode 0x01 where a match or the end must come",
            DAMAGED
        )),
        "code_bad_stream: lz77::decompress"
    );
}

#[test]
pub fn code_over_bound() {
    let limits = Limits {
        max_bytes: 8,
        ..Limits::default()
    };
    container_refuses(
        &[0u8; 16],
        &limits,
        &want(
            OVER_BOUND,
            None,
            "the file is 16 bytes, over the limit of 8",
            "raise the file limit for a file you trust",
        ),
        "code_over_bound",
    );
}

#[test]
pub fn code_bad_container() {
    // the right stamp and length, no security flags, the masked header all zero bytes
    container_refuses(
        &stamped(b"AC1018", 0x100),
        &Limits::default(),
        &want(
            BAD_CONTAINER,
            Some(0x80),
            "the file header's id is not the 2004 family's",
            DAMAGED,
        ),
        "code_bad_container",
    );
}

#[test]
pub fn code_encrypted() {
    let mut b = stamped(b"AC1018", 0x100);
    b[0x18] = 1;
    container_refuses(
        &b,
        &Limits::default(),
        &want(
            ENCRYPTED,
            None,
            "the file's security flags are set (0x1): an encrypted or password-protected drawing is not read",
            "open it in the app that made it, remove the password, and save a copy",
        ),
        "code_encrypted",
    );
}

#[test]
pub fn code_unsupported_version() {
    container_refuses(
        &stamped(b"AC1099", 0x100),
        &Limits::default(),
        &want(
            UNSUPPORTED_VERSION,
            None,
            "version AC1099: this reader reads the 2004 to 2018 family (AC1018, AC1024, AC1027, AC1032)",
            "save the drawing as DWG 2018 or as DXF in the app that made it",
        ),
        "code_unsupported_version",
    );
}

#[test]
pub fn code_not_dwg() {
    container_refuses(
        b"not a drawing at all",
        &Limits::default(),
        &want(
            NOT_DWG,
            None,
            "not a DWG file: no version stamp",
            "open the file with the reader for its format",
        ),
        "code_not_dwg",
    );
}

#[test]
pub fn code_section_missing() {
    // a whole container whose section map holds no object map: the drawing's open asks for
    // it first, and a host sees the model's address not found
    let b = support::container::build(&support::container::standard()).bytes;
    let limits = Limits::default();
    let c = read_container(&b, &limits)
        .unwrap_or_else(|e| panic!("code_section_missing: the container: {}", e.summary()));
    let missing = want(
        NOT_FOUND,
        None,
        "no section \"AcDb:Handles\" in the section map",
        "list the container's sections",
    );
    assert_eq!(
        read_section(&b, &c, "AcDb:Handles", &limits).err().as_ref(),
        Some(&missing),
        "code_section_missing: read_section"
    );
    assert_eq!(
        DwgDrawing::open(&b, &limits).err().as_ref(),
        Some(&missing),
        "code_section_missing: DwgDrawing::open"
    );
}

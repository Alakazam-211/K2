//! Versioned `K2_EMBED_V1` binary payload format stored inside the Mach-O
//! `__K2EMBED,__payload` section.
//!
//! Layout (all integers little-endian):
//!
//! - Header (32 bytes, 16-byte aligned):
//!   - `0..12`:  magic `b"K2_EMBED_V1\0"`
//!   - `12..16`: version (`u32 = 1`)
//!   - `16..20`: flags (`u32 = 0`)
//!   - `20..24`: entry_count (`u32 = 2`)
//!   - `24..32`: total_len (`u64`, exact byte length of the blob)
//!
//! - Entries (each starts on a 16-byte boundary):
//!   - `+0..4`:   kind (`u32`: `1` = `k2-ptyd`, `2` = `k2-export`)
//!   - `+4..8`:   reserved (`u32 = 0`)
//!   - `+8..16`:  payload_len (`u64`, strictly `> 4096`)
//!   - `+16..80`: sha256_hex (`[u8; 64]`, lowercase ASCII hex of payload)
//!   - `+80..80+payload_len`: raw signed Mach-O payload bytes (16-byte aligned)
//!   - trailing zero padding to the next 16-byte boundary (0..15 bytes)
//!
//! Storing the raw signed Mach-O bytes alongside their lowercase 64-byte ASCII
//! hex SHA-256 preserves exact compatibility with `scripts/k2sign/k2sign.py`
//! (`embedded_signed_machos`) and `scripts/linux-ptyd-embed.sh` checks.

use std::fmt;

use sha2::{Digest, Sha256};

/// Magic bytes identifying a `K2_EMBED_V1` payload.
pub const MAGIC_V1: &[u8; 12] = b"K2_EMBED_V1\0";
/// Format version for `K2_EMBED_V1`.
pub const VERSION_V1: u32 = 1;
/// Exact entry count required in `K2_EMBED_V1` (`k2-ptyd` + `k2-export`).
pub const ENTRY_COUNT_V1: u32 = 2;
/// Fixed header size in bytes (multiple of 16).
pub const HEADER_LEN: usize = 32;
/// Fixed per-entry header size in bytes (multiple of 16).
pub const ENTRY_HEADER_LEN: usize = 80;
/// Alignment for entries and embedded payloads.
pub const ENTRY_ALIGN: usize = 16;
/// Minimum allowed payload length in bytes (matches `build.rs` and `k2sign.py`).
pub const MIN_PAYLOAD_LEN: usize = 4097;
/// Marker present only in test-hostile `k2-export` builds; never embed.
pub const EXPORT_TEST_HOSTILE_MARKER: &[u8] = b"K2_EXPORT_TEST_HOSTILE_ENABLED";

/// Entry kind discriminator for `k2-ptyd`.
pub const KIND_PTYD: u32 = 1;
/// Entry kind discriminator for `k2-export`.
pub const KIND_EXPORT: u32 = 2;

/// Which embedded helper binary to select from a decoded bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
    Ptyd,
    Export,
}

impl EmbedKind {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Ptyd => KIND_PTYD,
            Self::Export => KIND_EXPORT,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ptyd => "k2-ptyd",
            Self::Export => "k2-export",
        }
    }

    pub fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            KIND_PTYD => Some(Self::Ptyd),
            KIND_EXPORT => Some(Self::Export),
            _ => None,
        }
    }
}

/// One validated embedded helper entry borrowing directly from the section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedEntry<'a> {
    pub kind: EmbedKind,
    pub bytes: &'a [u8],
    pub sha256_hex: &'a str,
}

/// Decoded and SHA-256-verified `K2_EMBED_V1` bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedBundle<'a> {
    pub ptyd: EmbeddedEntry<'a>,
    pub export: EmbeddedEntry<'a>,
}

impl<'a> EmbeddedBundle<'a> {
    pub fn get(&self, kind: EmbedKind) -> EmbeddedEntry<'a> {
        match kind {
            EmbedKind::Ptyd => self.ptyd,
            EmbedKind::Export => self.export,
        }
    }
}

/// Errors returned while encoding or decoding `K2_EMBED_V1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    PayloadTooSmall { kind: &'static str, len: usize },
    HostileExportBuild,
    Truncated { context: &'static str, need: usize, have: usize },
    BadMagic,
    UnsupportedVersion(u32),
    NonZeroFlags(u32),
    BadEntryCount(u32),
    TotalLenMismatch { declared: u64, actual: usize },
    NonZeroReserved { entry: usize, reserved: u32 },
    UnknownKind { entry: usize, kind: u32 },
    DuplicateKind(EmbedKind),
    MissingKind(EmbedKind),
    InvalidSha256Hex { kind: EmbedKind },
    HashMismatch { kind: EmbedKind, expected: String, actual: String },
    NonZeroPadding { entry: usize },
    TrailingBytes { extra: usize },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooSmall { kind, len } => {
                write!(f, "{kind} payload is too small ({len} bytes; minimum is {MIN_PAYLOAD_LEN})")
            }
            Self::HostileExportBuild => {
                write!(f, "k2-export carries test-hostile marker; refusing to embed")
            }
            Self::Truncated { context, need, have } => {
                write!(f, "K2_EMBED_V1 truncated at {context}: need {need} bytes, have {have}")
            }
            Self::BadMagic => write!(f, "K2_EMBED_V1 header magic mismatch"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported K2_EMBED_V1 version {v}"),
            Self::NonZeroFlags(v) => write!(f, "K2_EMBED_V1 flags must be 0, got {v:#x}"),
            Self::BadEntryCount(n) => {
                write!(f, "K2_EMBED_V1 entry_count must be {ENTRY_COUNT_V1}, got {n}")
            }
            Self::TotalLenMismatch { declared, actual } => {
                write!(f, "K2_EMBED_V1 total_len mismatch: header declares {declared}, section has {actual}")
            }
            Self::NonZeroReserved { entry, reserved } => {
                write!(f, "K2_EMBED_V1 entry {entry} reserved field must be 0, got {reserved:#x}")
            }
            Self::UnknownKind { entry, kind } => {
                write!(f, "K2_EMBED_V1 entry {entry} has unknown kind {kind}")
            }
            Self::DuplicateKind(kind) => write!(f, "K2_EMBED_V1 contains duplicate {} entry", kind.name()),
            Self::MissingKind(kind) => write!(f, "K2_EMBED_V1 is missing required {} entry", kind.name()),
            Self::InvalidSha256Hex { kind } => {
                write!(f, "K2_EMBED_V1 {} sha256_hex is not 64 lowercase ASCII hex chars", kind.name())
            }
            Self::HashMismatch { kind, expected, actual } => {
                write!(f, "K2_EMBED_V1 {} SHA-256 mismatch: expected {expected}, computed {actual}", kind.name())
            }
            Self::NonZeroPadding { entry } => {
                write!(f, "K2_EMBED_V1 entry {entry} has non-zero alignment padding")
            }
            Self::TrailingBytes { extra } => {
                write!(f, "K2_EMBED_V1 has {extra} unexpected trailing bytes")
            }
        }
    }
}

impl std::error::Error for FormatError {}

/// Compute the lowercase 64-char ASCII hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn pad_to_align(len: usize, align: usize) -> usize {
    let rem = len % align;
    if rem == 0 { 0 } else { align - rem }
}

fn is_lower_hex_64(bytes: &[u8]) -> bool {
    bytes.len() == 64 && bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_u32_le(data: &[u8], off: usize, context: &'static str) -> Result<u32, FormatError> {
    let end = off.checked_add(4).ok_or(FormatError::Truncated { context, need: usize::MAX, have: data.len() })?;
    let slice = data.get(off..end).ok_or(FormatError::Truncated { context, need: end, have: data.len() })?;
    let mut arr = [0u8; 4];
    arr.copy_from_slice(slice);
    Ok(u32::from_le_bytes(arr))
}

fn read_u64_le(data: &[u8], off: usize, context: &'static str) -> Result<u64, FormatError> {
    let end = off.checked_add(8).ok_or(FormatError::Truncated { context, need: usize::MAX, have: data.len() })?;
    let slice = data.get(off..end).ok_or(FormatError::Truncated { context, need: end, have: data.len() })?;
    let mut arr = [0u8; 8];
    arr.copy_from_slice(slice);
    Ok(u64::from_le_bytes(arr))
}

/// Deterministically encode `ptyd` and `export` into a `K2_EMBED_V1` blob.
pub fn encode_v1(ptyd: &[u8], export: &[u8]) -> Result<Vec<u8>, FormatError> {
    if ptyd.len() < MIN_PAYLOAD_LEN {
        return Err(FormatError::PayloadTooSmall { kind: EmbedKind::Ptyd.name(), len: ptyd.len() });
    }
    if export.len() < MIN_PAYLOAD_LEN {
        return Err(FormatError::PayloadTooSmall { kind: EmbedKind::Export.name(), len: export.len() });
    }
    if export.windows(EXPORT_TEST_HOSTILE_MARKER.len()).any(|w| w == EXPORT_TEST_HOSTILE_MARKER) {
        return Err(FormatError::HostileExportBuild);
    }

    let ptyd_pad = pad_to_align(ptyd.len(), ENTRY_ALIGN);
    let export_pad = pad_to_align(export.len(), ENTRY_ALIGN);
    let total_len = HEADER_LEN
        + ENTRY_HEADER_LEN
        + ptyd.len()
        + ptyd_pad
        + ENTRY_HEADER_LEN
        + export.len()
        + export_pad;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC_V1);
    out.extend_from_slice(&VERSION_V1.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&ENTRY_COUNT_V1.to_le_bytes());
    out.extend_from_slice(&(total_len as u64).to_le_bytes());
    debug_assert_eq!(out.len(), HEADER_LEN);

    for (kind, payload, pad) in [
        (EmbedKind::Ptyd, ptyd, ptyd_pad),
        (EmbedKind::Export, export, export_pad),
    ] {
        debug_assert_eq!(out.len() % ENTRY_ALIGN, 0);
        let sha = sha256_hex(payload);
        debug_assert_eq!(sha.len(), 64);
        out.extend_from_slice(&kind.as_u32().to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(sha.as_bytes());
        debug_assert_eq!(out.len() % ENTRY_ALIGN, 0);
        out.extend_from_slice(payload);
        out.resize(out.len() + pad, 0);
    }

    debug_assert_eq!(out.len(), total_len);
    Ok(out)
}

/// Strictly decode and SHA-256 verify a `K2_EMBED_V1` blob.
pub fn decode_v1(data: &[u8]) -> Result<EmbeddedBundle<'_>, FormatError> {
    if data.len() < HEADER_LEN {
        return Err(FormatError::Truncated { context: "header", need: HEADER_LEN, have: data.len() });
    }
    if &data[0..12] != MAGIC_V1 {
        return Err(FormatError::BadMagic);
    }
    let version = read_u32_le(data, 12, "version")?;
    if version != VERSION_V1 {
        return Err(FormatError::UnsupportedVersion(version));
    }
    let flags = read_u32_le(data, 16, "flags")?;
    if flags != 0 {
        return Err(FormatError::NonZeroFlags(flags));
    }
    let entry_count = read_u32_le(data, 20, "entry_count")?;
    if entry_count != ENTRY_COUNT_V1 {
        return Err(FormatError::BadEntryCount(entry_count));
    }
    let total_len = read_u64_le(data, 24, "total_len")?;
    if total_len != data.len() as u64 {
        return Err(FormatError::TotalLenMismatch { declared: total_len, actual: data.len() });
    }

    let mut pos = HEADER_LEN;
    let mut ptyd: Option<EmbeddedEntry<'_>> = None;
    let mut export: Option<EmbeddedEntry<'_>> = None;

    for idx in 0..entry_count as usize {
        let entry_hdr_end = pos
            .checked_add(ENTRY_HEADER_LEN)
            .ok_or(FormatError::Truncated { context: "entry header", need: usize::MAX, have: data.len() })?;
        if entry_hdr_end > data.len() {
            return Err(FormatError::Truncated { context: "entry header", need: entry_hdr_end, have: data.len() });
        }

        let raw_kind = read_u32_le(data, pos, "entry kind")?;
        let kind = EmbedKind::from_u32(raw_kind).ok_or(FormatError::UnknownKind { entry: idx, kind: raw_kind })?;
        let reserved = read_u32_le(data, pos + 4, "entry reserved")?;
        if reserved != 0 {
            return Err(FormatError::NonZeroReserved { entry: idx, reserved });
        }
        let payload_len_u64 = read_u64_le(data, pos + 8, "entry payload_len")?;
        let payload_len = usize::try_from(payload_len_u64)
            .map_err(|_| FormatError::Truncated { context: "entry payload", need: usize::MAX, have: data.len() })?;
        if payload_len < MIN_PAYLOAD_LEN {
            return Err(FormatError::PayloadTooSmall { kind: kind.name(), len: payload_len });
        }

        let sha_bytes = &data[pos + 16..pos + 80];
        if !is_lower_hex_64(sha_bytes) {
            return Err(FormatError::InvalidSha256Hex { kind });
        }
        let sha_str = std::str::from_utf8(sha_bytes).map_err(|_| FormatError::InvalidSha256Hex { kind })?;

        let payload_start = entry_hdr_end;
        let payload_end = payload_start
            .checked_add(payload_len)
            .ok_or(FormatError::Truncated { context: "entry payload", need: usize::MAX, have: data.len() })?;
        if payload_end > data.len() {
            return Err(FormatError::Truncated { context: "entry payload", need: payload_end, have: data.len() });
        }
        let payload = &data[payload_start..payload_end];

        let actual_sha = sha256_hex(payload);
        if actual_sha != sha_str {
            return Err(FormatError::HashMismatch {
                kind,
                expected: sha_str.to_string(),
                actual: actual_sha,
            });
        }

        let pad = pad_to_align(payload_len, ENTRY_ALIGN);
        let next_pos = payload_end
            .checked_add(pad)
            .ok_or(FormatError::Truncated { context: "entry padding", need: usize::MAX, have: data.len() })?;
        if next_pos > data.len() {
            return Err(FormatError::Truncated { context: "entry padding", need: next_pos, have: data.len() });
        }
        if data[payload_end..next_pos].iter().any(|&b| b != 0) {
            return Err(FormatError::NonZeroPadding { entry: idx });
        }

        let entry = EmbeddedEntry { kind, bytes: payload, sha256_hex: sha_str };
        match kind {
            EmbedKind::Ptyd => {
                if ptyd.is_some() {
                    return Err(FormatError::DuplicateKind(EmbedKind::Ptyd));
                }
                ptyd = Some(entry);
            }
            EmbedKind::Export => {
                if export.is_some() {
                    return Err(FormatError::DuplicateKind(EmbedKind::Export));
                }
                export = Some(entry);
            }
        }
        pos = next_pos;
    }

    if pos != data.len() {
        return Err(FormatError::TrailingBytes { extra: data.len() - pos });
    }

    let ptyd = ptyd.ok_or(FormatError::MissingKind(EmbedKind::Ptyd))?;
    let export = export.ok_or(FormatError::MissingKind(EmbedKind::Export))?;
    Ok(EmbeddedBundle { ptyd, export })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(tag: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| tag.wrapping_add((i % 251) as u8)).collect()
    }

    #[test]
    fn round_trip_is_deterministic_and_aligned() {
        let ptyd = sample(0x11, 5003);
        let export = sample(0x77, 6149);
        let blob1 = encode_v1(&ptyd, &export).expect("encode 1");
        let blob2 = encode_v1(&ptyd, &export).expect("encode 2");
        assert_eq!(blob1, blob2, "encoding must be deterministic");

        let bundle = decode_v1(&blob1).expect("decode");
        assert_eq!(bundle.ptyd.bytes, ptyd.as_slice());
        assert_eq!(bundle.ptyd.sha256_hex, sha256_hex(&ptyd));
        assert_eq!(bundle.export.bytes, export.as_slice());
        assert_eq!(bundle.export.sha256_hex, sha256_hex(&export));
        assert_eq!(blob1.len() % ENTRY_ALIGN, 0);
    }

    #[test]
    fn rejects_small_payloads_and_hostile_export() {
        let ok = sample(1, 5000);
        let tiny = vec![0u8; 4096];
        assert!(matches!(encode_v1(&tiny, &ok), Err(FormatError::PayloadTooSmall { kind: "k2-ptyd", .. })));
        assert!(matches!(encode_v1(&ok, &tiny), Err(FormatError::PayloadTooSmall { kind: "k2-export", .. })));

        let mut hostile = sample(2, 5000);
        hostile[100..100 + EXPORT_TEST_HOSTILE_MARKER.len()].copy_from_slice(EXPORT_TEST_HOSTILE_MARKER);
        assert_eq!(encode_v1(&ok, &hostile), Err(FormatError::HostileExportBuild));
    }

    #[test]
    fn rejects_one_bit_corruption_in_payload_or_hash() {
        let ptyd = sample(0x31, 4500);
        let export = sample(0x52, 4600);
        let mut blob = encode_v1(&ptyd, &export).expect("encode");

        // Flip 1 bit in ptyd payload.
        blob[HEADER_LEN + ENTRY_HEADER_LEN + 7] ^= 0x01;
        assert!(matches!(decode_v1(&blob), Err(FormatError::HashMismatch { kind: EmbedKind::Ptyd, .. })));

        // Restore ptyd, corrupt export payload.
        blob[HEADER_LEN + ENTRY_HEADER_LEN + 7] ^= 0x01;
        let export_payload_off = blob.len() - export.len() - pad_to_align(export.len(), ENTRY_ALIGN);
        blob[export_payload_off + 123] ^= 0x80;
        assert!(matches!(decode_v1(&blob), Err(FormatError::HashMismatch { kind: EmbedKind::Export, .. })));

        // Restore export, make hex uppercase (invalid).
        blob[export_payload_off + 123] ^= 0x80;
        let hex_off = HEADER_LEN + 16;
        blob[hex_off] = b'A';
        assert_eq!(decode_v1(&blob), Err(FormatError::InvalidSha256Hex { kind: EmbedKind::Ptyd }));
    }

    #[test]
    fn rejects_truncation_trailing_bytes_and_nonzero_padding() {
        let ptyd = sample(0x41, 4101); // needs 11 bytes of padding
        let export = sample(0x42, 4103); // needs 9 bytes of padding
        let blob = encode_v1(&ptyd, &export).expect("encode");

        // Truncated header.
        assert!(matches!(decode_v1(&blob[..10]), Err(FormatError::Truncated { .. })));

        // Truncated body.
        assert!(matches!(decode_v1(&blob[..blob.len() - 1]), Err(FormatError::TotalLenMismatch { .. })));

        // Trailing bytes (even if total_len is patched to match).
        let mut with_extra = blob.clone();
        with_extra.extend_from_slice(&[0u8; 16]);
        let new_len = with_extra.len() as u64;
        with_extra[24..32].copy_from_slice(&new_len.to_le_bytes());
        assert_eq!(decode_v1(&with_extra), Err(FormatError::TrailingBytes { extra: 16 }));

        // Non-zero padding byte after ptyd payload.
        let mut bad_pad = blob.clone();
        bad_pad[HEADER_LEN + ENTRY_HEADER_LEN + ptyd.len()] = 0xff;
        assert_eq!(decode_v1(&bad_pad), Err(FormatError::NonZeroPadding { entry: 0 }));
    }

    #[test]
    fn rejects_bad_magic_version_flags_and_duplicate_kind() {
        let ptyd = sample(0x10, 4200);
        let export = sample(0x20, 4200);
        let blob = encode_v1(&ptyd, &export).expect("encode");

        let mut bad = blob.clone();
        bad[0] = b'X';
        assert_eq!(decode_v1(&bad), Err(FormatError::BadMagic));

        let mut bad = blob.clone();
        bad[12..16].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(decode_v1(&bad), Err(FormatError::UnsupportedVersion(2)));

        let mut bad = blob.clone();
        bad[16..20].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(decode_v1(&bad), Err(FormatError::NonZeroFlags(1)));

        // Duplicate KIND_PTYD on the second entry.
        let mut bad = blob.clone();
        let entry2_off = HEADER_LEN + ENTRY_HEADER_LEN + ptyd.len() + pad_to_align(ptyd.len(), ENTRY_ALIGN);
        bad[entry2_off..entry2_off + 4].copy_from_slice(&KIND_PTYD.to_le_bytes());
        assert_eq!(decode_v1(&bad), Err(FormatError::DuplicateKind(EmbedKind::Ptyd)));
    }
}

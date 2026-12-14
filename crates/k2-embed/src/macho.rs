//! Deterministic 64-bit Mach-O (`arm64` and `x86_64`) parser, `LC_CODE_SIGNATURE`
//! stripper, `__K2EMBED,__payload` segment injector, `__LINKEDIT` relocator,
//! and verifier.
//!
//! Pure Rust with zero external C dependencies. Fails closed on any unknown
//! load command or broken offset invariant.

use std::fmt;

use crate::format::{decode_v1, encode_v1, EmbeddedBundle, FormatError, MIN_PAYLOAD_LEN};
use crate::{SECTION_NAME, SEGMENT_NAME};

pub const MH_MAGIC_64: u32 = 0xFEED_FACF;
pub const MH_EXECUTE: u32 = 2;

pub const CPU_TYPE_X86_64: u32 = 0x0100_0007;
pub const CPU_TYPE_ARM64: u32 = 0x0100_000C;

pub const CPU_SUBTYPE_ARM64_ALL: u32 = 0;
pub const CPU_SUBTYPE_X86_64_ALL: u32 = 3;
pub const CPU_SUBTYPE_MASK: u32 = 0x00FF_FFFF;

pub const VM_PROT_READ: u32 = 1;

pub const PAGE_SIZE_ARM64: u64 = 0x4000; // 16 KiB
pub const PAGE_SIZE_X86_64: u64 = 0x1000; // 4 KiB
/// Segment alignment used for `__K2EMBED` on both architectures (16 KiB is a
/// multiple of both arm64's 16 KiB page and x86_64's 4 KiB page).
pub const EMBED_SEGMENT_ALIGN: u64 = 0x4000;

pub const MACH_HEADER_64_SIZE: usize = 32;
pub const SEGMENT_COMMAND_64_SIZE: usize = 72;
pub const SECTION_64_SIZE: usize = 80;
pub const EMBED_CMD_SIZE: usize = SEGMENT_COMMAND_64_SIZE + SECTION_64_SIZE; // 152 bytes
pub const CODE_SIG_CMD_SIZE: usize = 16;

// Section types (low byte of section_64.flags) that have no file bytes.
const SECTION_TYPE_MASK: u32 = 0x0000_00FF;
const S_ZEROFILL: u32 = 0x1;
const S_GB_ZEROFILL: u32 = 0xC;
const S_THREAD_LOCAL_ZEROFILL: u32 = 0x12;

// Mach-O load command identifiers (`<mach-o/loader.h>`).
pub const LC_REQ_DYLD: u32 = 0x8000_0000;
pub const LC_SYMTAB: u32 = 0x02;
pub const LC_UNIXTHREAD: u32 = 0x05;
pub const LC_DYSYMTAB: u32 = 0x0B;
pub const LC_LOAD_DYLIB: u32 = 0x0C;
pub const LC_ID_DYLIB: u32 = 0x0D;
pub const LC_LOAD_DYLINKER: u32 = 0x0E;
pub const LC_SUB_FRAMEWORK: u32 = 0x12;
pub const LC_SUB_UMBRELLA: u32 = 0x13;
pub const LC_SUB_CLIENT: u32 = 0x14;
pub const LC_SUB_LIBRARY: u32 = 0x15;
pub const LC_LOAD_WEAK_DYLIB: u32 = 0x18 | LC_REQ_DYLD;
pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_ROUTINES_64: u32 = 0x1A;
pub const LC_UUID: u32 = 0x1B;
pub const LC_RPATH: u32 = 0x1C | LC_REQ_DYLD;
pub const LC_CODE_SIGNATURE: u32 = 0x1D;
pub const LC_SEGMENT_SPLIT_INFO: u32 = 0x1E;
pub const LC_REEXPORT_DYLIB: u32 = 0x1F | LC_REQ_DYLD;
pub const LC_LAZY_LOAD_DYLIB: u32 = 0x20;
pub const LC_DYLD_INFO: u32 = 0x22;
pub const LC_DYLD_INFO_ONLY: u32 = 0x22 | LC_REQ_DYLD;
pub const LC_LOAD_UPWARD_DYLIB: u32 = 0x23 | LC_REQ_DYLD;
pub const LC_VERSION_MIN_MACOSX: u32 = 0x24;
pub const LC_FUNCTION_STARTS: u32 = 0x26;
pub const LC_DYLD_ENVIRONMENT: u32 = 0x27;
pub const LC_MAIN: u32 = 0x28 | LC_REQ_DYLD;
pub const LC_DATA_IN_CODE: u32 = 0x29;
pub const LC_SOURCE_VERSION: u32 = 0x2A;
pub const LC_DYLIB_CODE_SIGN_DRS: u32 = 0x2B;
pub const LC_ENCRYPTION_INFO_64: u32 = 0x2C;
pub const LC_LINKER_OPTION: u32 = 0x2D;
pub const LC_LINKER_OPTIMIZATION_HINT: u32 = 0x2E;
pub const LC_NOTE: u32 = 0x31;
pub const LC_BUILD_VERSION: u32 = 0x32;
pub const LC_DYLD_EXPORTS_TRIE: u32 = 0x33 | LC_REQ_DYLD;
pub const LC_DYLD_CHAINED_FIXUPS: u32 = 0x34 | LC_REQ_DYLD;
pub const LC_ATOM_INFO: u32 = 0x36;
pub const LC_FUNCTION_VARIANTS: u32 = 0x37;
pub const LC_FUNCTION_VARIANT_FIXUPS: u32 = 0x38;
pub const LC_TARGET_TRIPLE: u32 = 0x39;
pub const LC_LAZY_LOAD_DYLIB_INFO: u32 = 0x3A;

/// Dedicated CLI exit code when a Mach-O lacks enough header padding for
/// `__K2EMBED,__payload` plus the reserved 16-byte `LC_CODE_SIGNATURE` slot.
/// Both `check-header` and `pack` return this exit code so release scripts can
/// distinguish insufficient header padding from all other errors (which exit `1`).
pub const EXIT_INSUFFICIENT_HEADER_PAD: i32 = 65;

/// Summary emitted by [`check_header_pad`] describing Mach-O header padding
/// headroom before the first section (or `__LINKEDIT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderPadReport {
    pub cpu_type: u32,
    pub stripped_code_signature: bool,
    pub needed: u64,
    pub available: u64,
    pub slack: u64,
}

/// Summary emitted by [`inject_k2embed`] describing the rewritten Mach-O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackReport {
    pub cpu_type: u32,
    pub old_size: usize,
    pub new_size: usize,
    pub stripped_code_signature: bool,
    pub embed_fileoff: u64,
    pub embed_vmaddr: u64,
    pub embed_filesize: u64,
    pub payload_len: usize,
    pub linkedit_delta: u64,
    pub relocated_commands: usize,
}

/// Errors produced during Mach-O parsing, packing, or verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachoError {
    Truncated(&'static str),
    NotMacho64(u32),
    UnsupportedCpu { cputype: u32, cpusubtype: u32 },
    NotExecutable(u32),
    BadLoadCommands(&'static str),
    UnknownLoadCommand(u32),
    EncryptedBinary,
    AlreadyEmbedded,
    MissingLinkedit,
    DuplicateLinkedit,
    LinkeditNotLast,
    InvalidLinkedit(&'static str),
    SegmentLayout(&'static str),
    DuplicateCodeSignature,
    InvalidCodeSignature(&'static str),
    LinkeditOffsetOutOfBounds { cmd: u32, field: &'static str, off: u64, size: u64 },
    ChainedFixupsInvalid(&'static str),
    InsufficientHeaderPadding { need: u64, have: u64 },
    OffsetOverflow(&'static str),
    InvalidEmbeddedBinary { label: &'static str, reason: String },
    Format(FormatError),
    MissingEmbedSection,
    MissingCodeSignature,
    ContentMismatch(&'static str),
}

impl From<FormatError> for MachoError {
    fn from(err: FormatError) -> Self {
        Self::Format(err)
    }
}

impl fmt::Display for MachoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated(ctx) => write!(f, "Mach-O truncated at {ctx}"),
            Self::NotMacho64(m) => write!(f, "expected 64-bit little-endian Mach-O (0xfeedfacf), got {m:#010x}"),
            Self::UnsupportedCpu { cputype, cpusubtype } => {
                write!(f, "unsupported Mach-O CPU {cputype:#x} subtype {cpusubtype:#x}")
            }
            Self::NotExecutable(ft) => write!(f, "expected MH_EXECUTE (2), got filetype {ft}"),
            Self::BadLoadCommands(msg) => write!(f, "invalid Mach-O load commands: {msg}"),
            Self::UnknownLoadCommand(cmd) => {
                write!(f, "unrecognized Mach-O load command {cmd:#x}; refusing to relocate blindly")
            }
            Self::EncryptedBinary => write!(f, "refusing to modify an encrypted Mach-O binary"),
            Self::AlreadyEmbedded => write!(f, "Mach-O already contains a {SEGMENT_NAME} segment"),
            Self::MissingLinkedit => write!(f, "Mach-O has no __LINKEDIT segment"),
            Self::DuplicateLinkedit => write!(f, "Mach-O has multiple __LINKEDIT segments"),
            Self::LinkeditNotLast => write!(f, "__LINKEDIT must be the last LC_SEGMENT_64 in the Mach-O"),
            Self::InvalidLinkedit(msg) => write!(f, "invalid __LINKEDIT segment: {msg}"),
            Self::SegmentLayout(msg) => write!(f, "unsupported Mach-O segment layout: {msg}"),
            Self::DuplicateCodeSignature => write!(f, "Mach-O has multiple LC_CODE_SIGNATURE commands"),
            Self::InvalidCodeSignature(msg) => write!(f, "invalid LC_CODE_SIGNATURE: {msg}"),
            Self::LinkeditOffsetOutOfBounds { cmd, field, off, size } => {
                write!(f, "load command {cmd:#x} field {field} ({off}..+{size}) lies outside stripped __LINKEDIT")
            }
            Self::ChainedFixupsInvalid(msg) => write!(f, "invalid LC_DYLD_CHAINED_FIXUPS: {msg}"),
            Self::InsufficientHeaderPadding { need, have } => write!(
                f,
                "not enough Mach-O header padding before first section: need {need} bytes \
                 (including 16 bytes reserved for codesign), have {have} bytes \
                 (link k2-daemon with -Wl,-headerpad,400)"
            ),
            Self::OffsetOverflow(what) => write!(f, "32-bit Mach-O offset overflow while updating {what}"),
            Self::InvalidEmbeddedBinary { label, reason } => {
                write!(f, "invalid embedded {label} Mach-O: {reason}")
            }
            Self::Format(e) => write!(f, "{e}"),
            Self::MissingEmbedSection => {
                write!(f, "Mach-O is missing {SEGMENT_NAME},{SECTION_NAME} section")
            }
            Self::MissingCodeSignature => write!(f, "Mach-O is missing LC_CODE_SIGNATURE"),
            Self::ContentMismatch(what) => write!(f, "embedded {what} bytes do not match expected file"),
        }
    }
}

impl std::error::Error for MachoError {}

fn read_u32(b: &[u8], off: usize, ctx: &'static str) -> Result<u32, MachoError> {
    let end = off.checked_add(4).ok_or(MachoError::Truncated(ctx))?;
    let s = b.get(off..end).ok_or(MachoError::Truncated(ctx))?;
    let mut arr = [0u8; 4];
    arr.copy_from_slice(s);
    Ok(u32::from_le_bytes(arr))
}

fn read_u64(b: &[u8], off: usize, ctx: &'static str) -> Result<u64, MachoError> {
    let end = off.checked_add(8).ok_or(MachoError::Truncated(ctx))?;
    let s = b.get(off..end).ok_or(MachoError::Truncated(ctx))?;
    let mut arr = [0u8; 8];
    arr.copy_from_slice(s);
    Ok(u64::from_le_bytes(arr))
}

fn write_u32(b: &mut [u8], off: usize, val: u32) {
    b[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn write_u64(b: &mut [u8], off: usize, val: u64) {
    b[off..off + 8].copy_from_slice(&val.to_le_bytes());
}

fn fixed_name_16(name: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    let bytes = name.as_bytes();
    let n = bytes.len().min(16);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

fn parse_name_16(raw: &[u8]) -> &str {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    std::str::from_utf8(&raw[..end]).unwrap_or("")
}

fn align_up(val: u64, align: u64) -> Result<u64, MachoError> {
    debug_assert!(align.is_power_of_two());
    let mask = align - 1;
    val.checked_add(mask).map(|v| v & !mask).ok_or(MachoError::OffsetOverflow("align_up"))
}

fn arch_page_size(cputype: u32, cpusubtype: u32) -> Result<u64, MachoError> {
    let sub = cpusubtype & CPU_SUBTYPE_MASK;
    match (cputype, sub) {
        (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL) => Ok(PAGE_SIZE_ARM64),
        (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL) => Ok(PAGE_SIZE_X86_64),
        _ => Err(MachoError::UnsupportedCpu { cputype, cpusubtype }),
    }
}

#[derive(Debug, Clone, Copy)]
struct MachHeader64 {
    cputype: u32,
    cpusubtype: u32,
    ncmds: u32,
    sizeofcmds: u32,
    flags: u32,
    reserved: u32,
}

fn parse_header(b: &[u8]) -> Result<MachHeader64, MachoError> {
    if b.len() < MACH_HEADER_64_SIZE {
        return Err(MachoError::Truncated("mach_header_64"));
    }
    let magic = read_u32(b, 0, "magic")?;
    if magic != MH_MAGIC_64 {
        return Err(MachoError::NotMacho64(magic));
    }
    let cputype = read_u32(b, 4, "cputype")?;
    let cpusubtype = read_u32(b, 8, "cpusubtype")?;
    let _ = arch_page_size(cputype, cpusubtype)?;
    let filetype = read_u32(b, 12, "filetype")?;
    if filetype != MH_EXECUTE {
        return Err(MachoError::NotExecutable(filetype));
    }
    let ncmds = read_u32(b, 16, "ncmds")?;
    let sizeofcmds = read_u32(b, 20, "sizeofcmds")?;
    let flags = read_u32(b, 24, "flags")?;
    let reserved = read_u32(b, 28, "reserved")?;
    let cmds_end = MACH_HEADER_64_SIZE
        .checked_add(sizeofcmds as usize)
        .ok_or(MachoError::BadLoadCommands("sizeofcmds overflow"))?;
    if cmds_end > b.len() {
        return Err(MachoError::Truncated("load commands table"));
    }
    Ok(MachHeader64 { cputype, cpusubtype, ncmds, sizeofcmds, flags, reserved })
}

#[derive(Debug, Clone, Copy)]
struct LoadCmdRef {
    cmd: u32,
    offset: usize,
    size: usize,
}

fn parse_load_commands(b: &[u8], hdr: &MachHeader64) -> Result<Vec<LoadCmdRef>, MachoError> {
    let mut cmds = Vec::with_capacity(hdr.ncmds as usize);
    let mut off = MACH_HEADER_64_SIZE;
    let end = MACH_HEADER_64_SIZE + hdr.sizeofcmds as usize;
    for _ in 0..hdr.ncmds {
        if off + 8 > end {
            return Err(MachoError::BadLoadCommands("command header exceeds sizeofcmds"));
        }
        let cmd = read_u32(b, off, "lc.cmd")?;
        let size = read_u32(b, off + 4, "lc.cmdsize")? as usize;
        if size < 8 || size % 8 != 0 {
            return Err(MachoError::BadLoadCommands("cmdsize must be >= 8 and 8-byte aligned"));
        }
        let next = off.checked_add(size).ok_or(MachoError::BadLoadCommands("cmdsize overflow"))?;
        if next > end {
            return Err(MachoError::BadLoadCommands("command body exceeds sizeofcmds"));
        }
        cmds.push(LoadCmdRef { cmd, offset: off, size });
        off = next;
    }
    if off != end {
        return Err(MachoError::BadLoadCommands("load commands do not fill sizeofcmds exactly"));
    }
    Ok(cmds)
}

#[derive(Debug, Clone, Copy)]
struct SegmentInfo {
    cmd_index: usize,
    seg_index: usize,
    vmaddr: u64,
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    nsects: u32,
}

fn parse_segment_64(b: &[u8], lc: LoadCmdRef, cmd_index: usize, seg_index: usize) -> Result<(&str, SegmentInfo), MachoError> {
    if lc.size < SEGMENT_COMMAND_64_SIZE {
        return Err(MachoError::BadLoadCommands("LC_SEGMENT_64 smaller than 72 bytes"));
    }
    let segname = parse_name_16(&b[lc.offset + 8..lc.offset + 24]);
    let vmaddr = read_u64(b, lc.offset + 24, "seg.vmaddr")?;
    let vmsize = read_u64(b, lc.offset + 32, "seg.vmsize")?;
    let fileoff = read_u64(b, lc.offset + 40, "seg.fileoff")?;
    let filesize = read_u64(b, lc.offset + 48, "seg.filesize")?;
    let nsects = read_u32(b, lc.offset + 64, "seg.nsects")?;
    let expected_size = SEGMENT_COMMAND_64_SIZE
        .checked_add((nsects as usize).checked_mul(SECTION_64_SIZE).ok_or(MachoError::BadLoadCommands("nsects overflow"))?)
        .ok_or(MachoError::BadLoadCommands("segment cmdsize overflow"))?;
    if lc.size != expected_size {
        return Err(MachoError::BadLoadCommands("LC_SEGMENT_64 cmdsize does not match nsects"));
    }
    Ok((segname, SegmentInfo { cmd_index, seg_index, vmaddr, vmsize, fileoff, filesize, nsects }))
}

fn is_linkedit_data_cmd(cmd: u32) -> bool {
    matches!(
        cmd,
        LC_FUNCTION_STARTS
            | LC_DATA_IN_CODE
            | LC_DYLIB_CODE_SIGN_DRS
            | LC_LINKER_OPTIMIZATION_HINT
            | LC_DYLD_EXPORTS_TRIE
            | LC_DYLD_CHAINED_FIXUPS
            | LC_SEGMENT_SPLIT_INFO
            | LC_ATOM_INFO
            | LC_FUNCTION_VARIANTS
            | LC_FUNCTION_VARIANT_FIXUPS
            | LC_LAZY_LOAD_DYLIB_INFO
    )
}

fn is_passthrough_no_linkedit_offset_cmd(cmd: u32) -> bool {
    matches!(
        cmd,
        LC_LOAD_DYLINKER
            | LC_UUID
            | LC_BUILD_VERSION
            | LC_VERSION_MIN_MACOSX
            | LC_SOURCE_VERSION
            | LC_LOAD_DYLIB
            | LC_ID_DYLIB
            | LC_LOAD_WEAK_DYLIB
            | LC_REEXPORT_DYLIB
            | LC_LAZY_LOAD_DYLIB
            | LC_LOAD_UPWARD_DYLIB
            | LC_RPATH
            | LC_UNIXTHREAD
            | LC_ROUTINES_64
            | LC_LINKER_OPTION
            | LC_DYLD_ENVIRONMENT
            | LC_SUB_FRAMEWORK
            | LC_SUB_UMBRELLA
            | LC_SUB_CLIENT
            | LC_SUB_LIBRARY
            | LC_TARGET_TRIPLE
    )
}

fn is_zerofill_section(flags: u32) -> bool {
    matches!(flags & SECTION_TYPE_MASK, S_ZEROFILL | S_GB_ZEROFILL | S_THREAD_LOCAL_ZEROFILL)
}

fn check_in_linkedit(
    cmd: u32,
    field: &'static str,
    off: u64,
    size: u64,
    le_start: u64,
    le_end: u64,
) -> Result<(), MachoError> {
    let end = off.checked_add(size).ok_or(MachoError::LinkeditOffsetOutOfBounds { cmd, field, off, size })?;
    if off < le_start || end > le_end {
        return Err(MachoError::LinkeditOffsetOutOfBounds { cmd, field, off, size });
    }
    Ok(())
}

fn shift_u32(val: u32, delta: u64, what: &'static str) -> Result<u32, MachoError> {
    let shifted = (val as u64).checked_add(delta).ok_or(MachoError::OffsetOverflow(what))?;
    u32::try_from(shifted).map_err(|_| MachoError::OffsetOverflow(what))
}

/// Validate that an embedded helper (`k2-ptyd` or `k2-export`) is a thin 64-bit
/// little-endian signed Mach-O executable of the daemon's own CPU and subtype,
/// whose `LC_CODE_SIGNATURE` extends to the exact end of `blob` (matching
/// `scripts/k2sign/k2sign.py:embedded_signed_machos`).
pub fn validate_embedded_macho(
    blob: &[u8],
    expected_cpu: u32,
    expected_subtype: u32,
    label: &'static str,
) -> Result<(), MachoError> {
    if blob.len() < MIN_PAYLOAD_LEN {
        return Err(MachoError::InvalidEmbeddedBinary {
            label,
            reason: format!("too small ({} bytes; minimum {MIN_PAYLOAD_LEN})", blob.len()),
        });
    }
    let hdr = parse_header(blob).map_err(|e| MachoError::InvalidEmbeddedBinary {
        label,
        reason: e.to_string(),
    })?;
    if hdr.cputype != expected_cpu || (hdr.cpusubtype & CPU_SUBTYPE_MASK) != (expected_subtype & CPU_SUBTYPE_MASK) {
        return Err(MachoError::InvalidEmbeddedBinary {
            label,
            reason: format!(
                "CPU/subtype mismatch: got {:#x}/{:#x}, daemon is {:#x}/{:#x}",
                hdr.cputype,
                hdr.cpusubtype & CPU_SUBTYPE_MASK,
                expected_cpu,
                expected_subtype & CPU_SUBTYPE_MASK
            ),
        });
    }
    let cmds = parse_load_commands(blob, &hdr).map_err(|e| MachoError::InvalidEmbeddedBinary {
        label,
        reason: e.to_string(),
    })?;
    let mut sig_end: Option<usize> = None;
    for lc in cmds {
        if lc.cmd == LC_CODE_SIGNATURE {
            if sig_end.is_some() {
                return Err(MachoError::InvalidEmbeddedBinary {
                    label,
                    reason: "multiple LC_CODE_SIGNATURE commands".into(),
                });
            }
            if lc.size != CODE_SIG_CMD_SIZE {
                return Err(MachoError::InvalidEmbeddedBinary {
                    label,
                    reason: "LC_CODE_SIGNATURE cmdsize != 16".into(),
                });
            }
            let dataoff = read_u32(blob, lc.offset + 8, "embed sig.dataoff")? as usize;
            let datasize = read_u32(blob, lc.offset + 12, "embed sig.datasize")? as usize;
            let end = dataoff.checked_add(datasize).ok_or_else(|| MachoError::InvalidEmbeddedBinary {
                label,
                reason: "LC_CODE_SIGNATURE overflow".into(),
            })?;
            sig_end = Some(end);
        } else if lc.cmd == LC_SEGMENT_64 {
            let (segname, _) = parse_segment_64(blob, lc, 0, 0).map_err(|e| MachoError::InvalidEmbeddedBinary {
                label,
                reason: e.to_string(),
            })?;
            if segname == SEGMENT_NAME {
                return Err(MachoError::InvalidEmbeddedBinary {
                    label,
                    reason: format!("embedded helper must not contain {SEGMENT_NAME} segment"),
                });
            }
        }
    }
    match sig_end {
        None => Err(MachoError::InvalidEmbeddedBinary {
            label,
            reason: "missing LC_CODE_SIGNATURE (must be signed before embedding)".into(),
        }),
        Some(end) if end != blob.len() => Err(MachoError::InvalidEmbeddedBinary {
            label,
            reason: format!("LC_CODE_SIGNATURE ends at {end}, but file length is {}", blob.len()),
        }),
        Some(_) => Ok(()),
    }
}

fn validate_chained_fixups(
    b: &[u8],
    dataoff: u64,
    datasize: u64,
    zero_fixup_seg_indices: &[usize],
    total_segments: usize,
) -> Result<(), MachoError> {
    if datasize == 0 {
        return Ok(());
    }
    let start = usize::try_from(dataoff).map_err(|_| MachoError::ChainedFixupsInvalid("dataoff overflow"))?;
    let size = usize::try_from(datasize).map_err(|_| MachoError::ChainedFixupsInvalid("datasize overflow"))?;
    let end = start.checked_add(size).ok_or(MachoError::ChainedFixupsInvalid("range overflow"))?;
    let slice = b.get(start..end).ok_or(MachoError::ChainedFixupsInvalid("out of bounds"))?;
    // dyld_chained_fixups_header is 28 bytes (7 x u32).
    if slice.len() < 28 {
        return Err(MachoError::ChainedFixupsInvalid("header smaller than 28 bytes"));
    }
    let fixups_version = read_u32(slice, 0, "chained.fixups_version")?;
    if fixups_version != 0 {
        return Err(MachoError::ChainedFixupsInvalid("unsupported fixups_version != 0"));
    }
    let starts_offset = read_u32(slice, 4, "chained.starts_offset")? as usize;
    if starts_offset == 0 {
        return Ok(());
    }
    if starts_offset + 4 > slice.len() {
        return Err(MachoError::ChainedFixupsInvalid("starts_offset out of bounds"));
    }
    let seg_count = read_u32(slice, starts_offset, "chained.seg_count")? as usize;
    if seg_count > total_segments {
        return Err(MachoError::ChainedFixupsInvalid("seg_count exceeds segment count"));
    }
    let table_end = starts_offset
        .checked_add(4)
        .and_then(|v| v.checked_add(seg_count.checked_mul(4)?))
        .ok_or(MachoError::ChainedFixupsInvalid("seg_info_offset table overflow"))?;
    if table_end > slice.len() {
        return Err(MachoError::ChainedFixupsInvalid("seg_info_offset table truncated"));
    }
    for &seg_idx in zero_fixup_seg_indices {
        if seg_idx < seg_count {
            let seg_fixup_off = read_u32(slice, starts_offset + 4 + seg_idx * 4, "chained.seg_off")?;
            if seg_fixup_off != 0 {
                return Err(MachoError::ChainedFixupsInvalid(
                    "__K2EMBED or __LINKEDIT unexpectedly carries chained fixups",
                ));
            }
        }
    }
    Ok(())
}

struct AnalyzedDaemon {
    hdr: MachHeader64,
    page_size: u64,
    cmds: Vec<LoadCmdRef>,
    le: SegmentInfo,
    stripped_sig: bool,
    stripped_le_end: u64,
    new_ncmds: u32,
    new_sizeofcmds: usize,
    pad: HeaderPadReport,
}

fn analyze_packable_daemon_body(
    daemon_bytes: &[u8],
    hdr: MachHeader64,
    page_size: u64,
) -> Result<AnalyzedDaemon, MachoError> {
    let cmds = parse_load_commands(daemon_bytes, &hdr)?;

    // Pass 1: inspect every load command, locate __LINKEDIT and optional
    // LC_CODE_SIGNATURE, track first section file offset, and reject unknown commands.
    let mut linkedit: Option<SegmentInfo> = None;
    let mut code_sig: Option<(usize, u32, u32)> = None;
    let mut total_segments: usize = 0;
    let mut last_seg_was_linkedit = false;
    let mut first_section_off: u64 = u64::MAX;

    for (idx, &lc) in cmds.iter().enumerate() {
        match lc.cmd {
            LC_SEGMENT_64 => {
                let seg_idx = total_segments;
                total_segments += 1;
                let (segname, info) = parse_segment_64(daemon_bytes, lc, idx, seg_idx)?;
                if segname == SEGMENT_NAME {
                    return Err(MachoError::AlreadyEmbedded);
                }
                if segname == "__LINKEDIT" {
                    if linkedit.is_some() {
                        return Err(MachoError::DuplicateLinkedit);
                    }
                    linkedit = Some(info);
                    last_seg_was_linkedit = true;
                } else {
                    last_seg_was_linkedit = false;
                    for s in 0..info.nsects as usize {
                        let soff = lc.offset + SEGMENT_COMMAND_64_SIZE + s * SECTION_64_SIZE;
                        let sect_size = read_u64(daemon_bytes, soff + 40, "sect.size")?;
                        let sect_off = read_u32(daemon_bytes, soff + 48, "sect.offset")? as u64;
                        let sect_flags = read_u32(daemon_bytes, soff + 64, "sect.flags")?;
                        if !is_zerofill_section(sect_flags) && sect_off > 0 && sect_size > 0 {
                            first_section_off = first_section_off.min(sect_off);
                        }
                    }
                }
            }
            LC_CODE_SIGNATURE => {
                if code_sig.is_some() {
                    return Err(MachoError::DuplicateCodeSignature);
                }
                if lc.size != CODE_SIG_CMD_SIZE {
                    return Err(MachoError::InvalidCodeSignature("cmdsize != 16"));
                }
                let dataoff = read_u32(daemon_bytes, lc.offset + 8, "sig.dataoff")?;
                let datasize = read_u32(daemon_bytes, lc.offset + 12, "sig.datasize")?;
                code_sig = Some((idx, dataoff, datasize));
            }
            LC_SYMTAB => {
                if lc.size != 24 {
                    return Err(MachoError::BadLoadCommands("LC_SYMTAB cmdsize != 24"));
                }
            }
            LC_DYSYMTAB => {
                if lc.size != 80 {
                    return Err(MachoError::BadLoadCommands("LC_DYSYMTAB cmdsize != 80"));
                }
            }
            LC_DYLD_INFO | LC_DYLD_INFO_ONLY => {
                if lc.size != 48 {
                    return Err(MachoError::BadLoadCommands("LC_DYLD_INFO cmdsize != 48"));
                }
            }
            LC_MAIN => {
                if lc.size != 24 {
                    return Err(MachoError::BadLoadCommands("LC_MAIN cmdsize != 24"));
                }
                let entryoff = read_u64(daemon_bytes, lc.offset + 8, "main.entryoff")?;
                if entryoff > 0 {
                    first_section_off = first_section_off.min(entryoff);
                }
            }
            LC_NOTE => {
                if lc.size != 40 {
                    return Err(MachoError::BadLoadCommands("LC_NOTE cmdsize != 40"));
                }
            }
            LC_ENCRYPTION_INFO_64 => {
                if lc.size != 24 {
                    return Err(MachoError::BadLoadCommands("LC_ENCRYPTION_INFO_64 cmdsize != 24"));
                }
                let cryptid = read_u32(daemon_bytes, lc.offset + 16, "enc.cryptid")?;
                if cryptid != 0 {
                    return Err(MachoError::EncryptedBinary);
                }
            }
            cmd if is_linkedit_data_cmd(cmd) => {
                if lc.size != 16 {
                    return Err(MachoError::BadLoadCommands("linkedit_data_command cmdsize != 16"));
                }
            }
            cmd if is_passthrough_no_linkedit_offset_cmd(cmd) => {}
            other => return Err(MachoError::UnknownLoadCommand(other)),
        }
    }

    let le = linkedit.ok_or(MachoError::MissingLinkedit)?;
    if !last_seg_was_linkedit {
        return Err(MachoError::LinkeditNotLast);
    }
    if le.nsects != 0 {
        return Err(MachoError::InvalidLinkedit("__LINKEDIT must have nsects == 0"));
    }
    if le.fileoff % page_size != 0 || le.vmaddr % page_size != 0 {
        return Err(MachoError::InvalidLinkedit("__LINKEDIT fileoff/vmaddr not page-aligned"));
    }
    let old_le_end = le.fileoff.checked_add(le.filesize).ok_or(MachoError::InvalidLinkedit("filesize overflow"))?;
    if old_le_end != daemon_bytes.len() as u64 {
        return Err(MachoError::InvalidLinkedit("__LINKEDIT does not end at EOF"));
    }

    // Verify all non-LINKEDIT segments stay strictly before __LINKEDIT in both file and VM.
    for (idx, &lc) in cmds.iter().enumerate() {
        if lc.cmd == LC_SEGMENT_64 && idx != le.cmd_index {
            let (_, seg) = parse_segment_64(daemon_bytes, lc, idx, 0)?;
            if seg.filesize > 0 {
                let seg_fend = seg.fileoff.checked_add(seg.filesize).ok_or(MachoError::SegmentLayout("fileoff overflow"))?;
                if seg_fend > le.fileoff {
                    return Err(MachoError::SegmentLayout("segment file range overlaps __LINKEDIT"));
                }
            }
            if seg.vmsize > 0 {
                let seg_vend = seg.vmaddr.checked_add(seg.vmsize).ok_or(MachoError::SegmentLayout("vmaddr overflow"))?;
                if seg_vend > le.vmaddr {
                    return Err(MachoError::SegmentLayout("segment VM range overlaps __LINKEDIT"));
                }
            }
        }
    }

    // Determine stripped __LINKEDIT end after removing LC_CODE_SIGNATURE (if present).
    let stripped_le_end = if let Some((_, sig_off, sig_size)) = code_sig {
        let sig_off_u64 = sig_off as u64;
        let sig_end = sig_off_u64
            .checked_add(sig_size as u64)
            .ok_or(MachoError::InvalidCodeSignature("dataoff + datasize overflow"))?;
        if sig_off_u64 < le.fileoff || sig_end > old_le_end {
            return Err(MachoError::InvalidCodeSignature("lies outside __LINKEDIT"));
        }
        if sig_end != old_le_end {
            return Err(MachoError::InvalidCodeSignature("does not end at __LINKEDIT EOF"));
        }
        sig_off_u64
    } else {
        old_le_end
    };

    // Verify every __LINKEDIT-referencing load command lies strictly within
    // [le.fileoff, stripped_le_end] (so stripping LC_CODE_SIGNATURE cannot clip any table).
    for &lc in &cmds {
        match lc.cmd {
            LC_SYMTAB => {
                let symoff = read_u32(daemon_bytes, lc.offset + 8, "symtab.symoff")? as u64;
                let nsyms = read_u32(daemon_bytes, lc.offset + 12, "symtab.nsyms")? as u64;
                let stroff = read_u32(daemon_bytes, lc.offset + 16, "symtab.stroff")? as u64;
                let strsize = read_u32(daemon_bytes, lc.offset + 20, "symtab.strsize")? as u64;
                if nsyms > 0 || symoff != 0 {
                    check_in_linkedit(LC_SYMTAB, "symoff", symoff, nsyms * 16, le.fileoff, stripped_le_end)?;
                }
                if strsize > 0 || stroff != 0 {
                    check_in_linkedit(LC_SYMTAB, "stroff", stroff, strsize, le.fileoff, stripped_le_end)?;
                }
            }
            LC_DYSYMTAB => {
                let pairs: [(&'static str, usize, usize, u64); 6] = [
                    ("tocoff", 32, 36, 8),
                    ("modtaboff", 40, 44, 56),
                    ("extrefsymoff", 48, 52, 4),
                    ("indirectsymoff", 56, 60, 4),
                    ("extreloff", 64, 68, 8),
                    ("locreloff", 72, 76, 8),
                ];
                for (name, off_pos, cnt_pos, elem_sz) in pairs {
                    let off = read_u32(daemon_bytes, lc.offset + off_pos, name)? as u64;
                    let cnt = read_u32(daemon_bytes, lc.offset + cnt_pos, name)? as u64;
                    if cnt > 0 || off != 0 {
                        check_in_linkedit(LC_DYSYMTAB, name, off, cnt * elem_sz, le.fileoff, stripped_le_end)?;
                    }
                }
            }
            LC_DYLD_INFO | LC_DYLD_INFO_ONLY => {
                let pairs: [(&'static str, usize); 5] = [
                    ("rebase_off", 8),
                    ("bind_off", 16),
                    ("weak_bind_off", 24),
                    ("lazy_bind_off", 32),
                    ("export_off", 40),
                ];
                for (name, pos) in pairs {
                    let off = read_u32(daemon_bytes, lc.offset + pos, name)? as u64;
                    let sz = read_u32(daemon_bytes, lc.offset + pos + 4, name)? as u64;
                    if sz > 0 || off != 0 {
                        check_in_linkedit(lc.cmd, name, off, sz, le.fileoff, stripped_le_end)?;
                    }
                }
            }
            LC_NOTE => {
                let off = read_u64(daemon_bytes, lc.offset + 24, "note.offset")?;
                let sz = read_u64(daemon_bytes, lc.offset + 32, "note.size")?;
                if off >= le.fileoff {
                    check_in_linkedit(LC_NOTE, "offset", off, sz, le.fileoff, stripped_le_end)?;
                } else if sz > 0 && off.saturating_add(sz) > le.fileoff {
                    return Err(MachoError::LinkeditOffsetOutOfBounds { cmd: LC_NOTE, field: "offset", off, size: sz });
                }
            }
            cmd if is_linkedit_data_cmd(cmd) => {
                let dataoff = read_u32(daemon_bytes, lc.offset + 8, "linkedit_data.dataoff")? as u64;
                let datasize = read_u32(daemon_bytes, lc.offset + 12, "linkedit_data.datasize")? as u64;
                if datasize > 0 || dataoff != 0 {
                    check_in_linkedit(cmd, "dataoff", dataoff, datasize, le.fileoff, stripped_le_end)?;
                }
                if cmd == LC_DYLD_CHAINED_FIXUPS {
                    validate_chained_fixups(daemon_bytes, dataoff, datasize, &[le.seg_index], total_segments)?;
                }
            }
            _ => {}
        }
    }

    // Verify header padding room (including +16 bytes so `codesign -s - --force`
    // can re-insert LC_CODE_SIGNATURE afterwards).
    let stripped_sig = code_sig.is_some();
    let new_ncmds = hdr
        .ncmds
        .checked_sub(if stripped_sig { 1 } else { 0 })
        .and_then(|v| v.checked_add(1))
        .ok_or(MachoError::BadLoadCommands("ncmds overflow"))?;
    let new_sizeofcmds = (hdr.sizeofcmds as usize)
        .checked_sub(if stripped_sig { CODE_SIG_CMD_SIZE } else { 0 })
        .and_then(|v| v.checked_add(EMBED_CMD_SIZE))
        .ok_or(MachoError::BadLoadCommands("sizeofcmds overflow"))?;

    let available = if first_section_off == u64::MAX {
        le.fileoff
    } else {
        first_section_off.min(le.fileoff)
    };
    let needed = (MACH_HEADER_64_SIZE + new_sizeofcmds + CODE_SIG_CMD_SIZE) as u64;
    if needed > available {
        return Err(MachoError::InsufficientHeaderPadding { need: needed, have: available });
    }
    let slack = available - needed;

    Ok(AnalyzedDaemon {
        hdr,
        page_size,
        cmds,
        le,
        stripped_sig,
        stripped_le_end,
        new_ncmds,
        new_sizeofcmds,
        pad: HeaderPadReport {
            cpu_type: hdr.cputype,
            stripped_code_signature: stripped_sig,
            needed,
            available,
            slack,
        },
    })
}

/// Check that a 64-bit Mach-O daemon binary is packable and has enough header
/// padding before its first section to inject `__K2EMBED,__payload` plus
/// reserve a 16-byte `LC_CODE_SIGNATURE` slot for post-pack `codesign`.
///
/// Shares the exact Mach-O parsing, load-command validation, `LC_CODE_SIGNATURE`
/// stripping calculation, and `first_section_off` check with [`inject_k2embed`].
pub fn check_header_pad(daemon_bytes: &[u8]) -> Result<HeaderPadReport, MachoError> {
    let hdr = parse_header(daemon_bytes)?;
    let page_size = arch_page_size(hdr.cputype, hdr.cpusubtype)?;
    analyze_packable_daemon_body(daemon_bytes, hdr, page_size).map(|a| a.pad)
}

/// Inject a page-aligned read-only non-executable `LC_SEGMENT_64`
/// (`__K2EMBED`, section `__payload`) containing `K2_EMBED_V1` (`ptyd_bytes` +
/// `export_bytes` + ASCII 64-hex SHA-256s) immediately before `__LINKEDIT`.
///
/// Strips any existing `LC_CODE_SIGNATURE` cleanly, relocates `__LINKEDIT` and
/// every load command offset into `__LINKEDIT`, verifies all invariants, and
/// returns the new Mach-O bytes ready for ad-hoc re-signing (`codesign -s - --force`).
pub fn inject_k2embed(
    daemon_bytes: &[u8],
    ptyd_bytes: &[u8],
    export_bytes: &[u8],
) -> Result<(Vec<u8>, PackReport), MachoError> {
    let hdr = parse_header(daemon_bytes)?;
    let page_size = arch_page_size(hdr.cputype, hdr.cpusubtype)?;
    validate_embedded_macho(ptyd_bytes, hdr.cputype, hdr.cpusubtype, "k2-ptyd")?;
    validate_embedded_macho(export_bytes, hdr.cputype, hdr.cpusubtype, "k2-export")?;

    let payload = encode_v1(ptyd_bytes, export_bytes)?;
    let AnalyzedDaemon {
        hdr,
        page_size,
        cmds,
        le,
        stripped_sig,
        stripped_le_end,
        new_ncmds,
        new_sizeofcmds,
        pad: _,
    } = analyze_packable_daemon_body(daemon_bytes, hdr, page_size)?;
    let stripped_le_len = stripped_le_end - le.fileoff;

    // Compute new __K2EMBED geometry and __LINKEDIT relocation delta.
    let embed_fileoff = le.fileoff;
    let embed_vmaddr = le.vmaddr;
    let embed_filesize = align_up(payload.len() as u64, EMBED_SEGMENT_ALIGN)?;
    let delta = embed_filesize;
    let new_le_fileoff = le.fileoff.checked_add(delta).ok_or(MachoError::OffsetOverflow("linkedit.fileoff"))?;
    let new_le_vmaddr = le.vmaddr.checked_add(delta).ok_or(MachoError::OffsetOverflow("linkedit.vmaddr"))?;
    let new_le_filesize = stripped_le_len;
    let new_le_vmsize = if new_le_filesize == 0 {
        0
    } else {
        align_up(new_le_filesize, page_size)?
    };

    let embed_sect_fileoff_u32 = u32::try_from(embed_fileoff).map_err(|_| MachoError::OffsetOverflow("__payload.offset"))?;
    let new_total_size_u64 = new_le_fileoff
        .checked_add(new_le_filesize)
        .ok_or(MachoError::OffsetOverflow("output file size"))?;
    let new_total_size = usize::try_from(new_total_size_u64).map_err(|_| MachoError::OffsetOverflow("output file size"))?;

    // Build output deterministically:
    //   [0 .. old_linkedit.fileoff]  (header + rebuilt load commands + __TEXT + __DATA*)
    //   [embed_fileoff .. +embed_filesize]  (K2_EMBED_V1 payload + zero pad)
    //   [new_le_fileoff .. +new_le_filesize] (stripped __LINKEDIT bytes)
    let prefix_len = usize::try_from(le.fileoff).map_err(|_| MachoError::OffsetOverflow("prefix len"))?;
    let mut out = Vec::with_capacity(new_total_size);
    out.extend_from_slice(&daemon_bytes[..prefix_len]);

    // Zero the header load-command region covering max(old, new + reserved
    // LC_CODE_SIGNATURE slot) so codesign always sees clean zeroed padding.
    let clear_end = MACH_HEADER_64_SIZE + (hdr.sizeofcmds as usize).max(new_sizeofcmds + CODE_SIG_CMD_SIZE);
    out[MACH_HEADER_64_SIZE..clear_end].fill(0);

    // Write updated mach_header_64.
    write_u32(&mut out, 0, MH_MAGIC_64);
    write_u32(&mut out, 4, hdr.cputype);
    write_u32(&mut out, 8, hdr.cpusubtype);
    write_u32(&mut out, 12, MH_EXECUTE);
    write_u32(&mut out, 16, new_ncmds);
    write_u32(&mut out, 20, u32::try_from(new_sizeofcmds).map_err(|_| MachoError::OffsetOverflow("sizeofcmds"))?);
    write_u32(&mut out, 24, hdr.flags);
    write_u32(&mut out, 28, hdr.reserved);

    // Emit rebuilt load commands.
    let mut w = MACH_HEADER_64_SIZE;
    let mut relocated_commands = 0usize;

    for (idx, &lc) in cmds.iter().enumerate() {
        if lc.cmd == LC_CODE_SIGNATURE {
            continue;
        }
        if idx == le.cmd_index {
            // Insert __K2EMBED LC_SEGMENT_64 + __payload section_64 immediately before __LINKEDIT.
            let seg = &mut out[w..w + EMBED_CMD_SIZE];
            seg.fill(0);
            write_u32(seg, 0, LC_SEGMENT_64);
            write_u32(seg, 4, EMBED_CMD_SIZE as u32);
            seg[8..24].copy_from_slice(&fixed_name_16(SEGMENT_NAME));
            write_u64(seg, 24, embed_vmaddr);
            write_u64(seg, 32, embed_filesize);
            write_u64(seg, 40, embed_fileoff);
            write_u64(seg, 48, embed_filesize);
            write_u32(seg, 56, VM_PROT_READ); // maxprot = VM_PROT_READ (read-only, non-exec)
            write_u32(seg, 60, VM_PROT_READ); // initprot = VM_PROT_READ (read-only, non-exec)
            write_u32(seg, 64, 1); // nsects = 1
            write_u32(seg, 68, 0); // flags = 0

            let sect = &mut seg[SEGMENT_COMMAND_64_SIZE..EMBED_CMD_SIZE];
            sect[0..16].copy_from_slice(&fixed_name_16(SECTION_NAME));
            sect[16..32].copy_from_slice(&fixed_name_16(SEGMENT_NAME));
            write_u64(sect, 32, embed_vmaddr);
            write_u64(sect, 40, payload.len() as u64);
            write_u32(sect, 48, embed_sect_fileoff_u32);
            write_u32(sect, 52, 4); // align = 2^4 = 16 bytes
            write_u32(sect, 56, 0); // reloff
            write_u32(sect, 60, 0); // nreloc
            write_u32(sect, 64, 0); // flags = S_REGULAR
            w += EMBED_CMD_SIZE;

            // Emit relocated __LINKEDIT.
            out[w..w + lc.size].copy_from_slice(&daemon_bytes[lc.offset..lc.offset + lc.size]);
            write_u64(&mut out, w + 24, new_le_vmaddr);
            write_u64(&mut out, w + 32, new_le_vmsize);
            write_u64(&mut out, w + 40, new_le_fileoff);
            write_u64(&mut out, w + 48, new_le_filesize);
            relocated_commands += 1;
            w += lc.size;
            continue;
        }

        // Copy command verbatim, then relocate any __LINKEDIT file offsets.
        out[w..w + lc.size].copy_from_slice(&daemon_bytes[lc.offset..lc.offset + lc.size]);
        match lc.cmd {
            LC_SYMTAB => {
                let symoff = read_u32(&out, w + 8, "symtab.symoff")?;
                let nsyms = read_u32(&out, w + 12, "symtab.nsyms")?;
                let stroff = read_u32(&out, w + 16, "symtab.stroff")?;
                let strsize = read_u32(&out, w + 20, "symtab.strsize")?;
                let mut touched = false;
                if nsyms > 0 || symoff != 0 {
                    write_u32(&mut out, w + 8, shift_u32(symoff, delta, "LC_SYMTAB.symoff")?);
                    touched = true;
                }
                if strsize > 0 || stroff != 0 {
                    write_u32(&mut out, w + 16, shift_u32(stroff, delta, "LC_SYMTAB.stroff")?);
                    touched = true;
                }
                if touched {
                    relocated_commands += 1;
                }
            }
            LC_DYSYMTAB => {
                let pairs: [(&'static str, usize, usize); 6] = [
                    ("LC_DYSYMTAB.tocoff", 32, 36),
                    ("LC_DYSYMTAB.modtaboff", 40, 44),
                    ("LC_DYSYMTAB.extrefsymoff", 48, 52),
                    ("LC_DYSYMTAB.indirectsymoff", 56, 60),
                    ("LC_DYSYMTAB.extreloff", 64, 68),
                    ("LC_DYSYMTAB.locreloff", 72, 76),
                ];
                let mut touched = false;
                for (name, off_pos, cnt_pos) in pairs {
                    let off = read_u32(&out, w + off_pos, name)?;
                    let cnt = read_u32(&out, w + cnt_pos, name)?;
                    if cnt > 0 || off != 0 {
                        write_u32(&mut out, w + off_pos, shift_u32(off, delta, name)?);
                        touched = true;
                    }
                }
                if touched {
                    relocated_commands += 1;
                }
            }
            LC_DYLD_INFO | LC_DYLD_INFO_ONLY => {
                let pairs: [(&'static str, usize); 5] = [
                    ("LC_DYLD_INFO.rebase_off", 8),
                    ("LC_DYLD_INFO.bind_off", 16),
                    ("LC_DYLD_INFO.weak_bind_off", 24),
                    ("LC_DYLD_INFO.lazy_bind_off", 32),
                    ("LC_DYLD_INFO.export_off", 40),
                ];
                let mut touched = false;
                for (name, pos) in pairs {
                    let off = read_u32(&out, w + pos, name)?;
                    let sz = read_u32(&out, w + pos + 4, name)?;
                    if sz > 0 || off != 0 {
                        write_u32(&mut out, w + pos, shift_u32(off, delta, name)?);
                        touched = true;
                    }
                }
                if touched {
                    relocated_commands += 1;
                }
            }
            LC_NOTE => {
                let off = read_u64(&out, w + 24, "note.offset")?;
                if off >= le.fileoff {
                    let new_off = off.checked_add(delta).ok_or(MachoError::OffsetOverflow("LC_NOTE.offset"))?;
                    write_u64(&mut out, w + 24, new_off);
                    relocated_commands += 1;
                }
            }
            cmd if is_linkedit_data_cmd(cmd) => {
                let dataoff = read_u32(&out, w + 8, "linkedit_data.dataoff")?;
                let datasize = read_u32(&out, w + 12, "linkedit_data.datasize")?;
                if datasize > 0 || dataoff != 0 {
                    write_u32(&mut out, w + 8, shift_u32(dataoff, delta, "linkedit_data.dataoff")?);
                    relocated_commands += 1;
                }
            }
            _ => {}
        }
        w += lc.size;
    }
    debug_assert_eq!(w, MACH_HEADER_64_SIZE + new_sizeofcmds);

    // Append __K2EMBED payload + page-alignment zero padding.
    out.extend_from_slice(&payload);
    let pad_bytes = usize::try_from(embed_filesize).map_err(|_| MachoError::OffsetOverflow("embed pad"))? - payload.len();
    out.resize(out.len() + pad_bytes, 0);

    // Append stripped __LINKEDIT payload verbatim.
    let stripped_end_usize = usize::try_from(stripped_le_end).map_err(|_| MachoError::OffsetOverflow("linkedit end"))?;
    out.extend_from_slice(&daemon_bytes[prefix_len..stripped_end_usize]);
    debug_assert_eq!(out.len(), new_total_size);

    // Self-verify all structural, section, and K2_EMBED_V1 invariants before returning.
    let _ = verify_packed_daemon(&out, Some(ptyd_bytes), Some(export_bytes), false)?;

    Ok((
        out,
        PackReport {
            cpu_type: hdr.cputype,
            old_size: daemon_bytes.len(),
            new_size: new_total_size,
            stripped_code_signature: stripped_sig,
            embed_fileoff,
            embed_vmaddr,
            embed_filesize,
            payload_len: payload.len(),
            linkedit_delta: delta,
            relocated_commands,
        },
    ))
}

/// Extract a named section `(segname, sectname)` from a 64-bit little-endian
/// Mach-O file buffer. Returns `Ok(None)` if the section is not present.
pub fn extract_section<'a>(
    macho_bytes: &'a [u8],
    target_seg: &str,
    target_sect: &str,
) -> Result<Option<&'a [u8]>, MachoError> {
    let hdr = parse_header(macho_bytes)?;
    let cmds = parse_load_commands(macho_bytes, &hdr)?;
    for (idx, lc) in cmds.into_iter().enumerate() {
        if lc.cmd != LC_SEGMENT_64 {
            continue;
        }
        let (segname, info) = parse_segment_64(macho_bytes, lc, idx, 0)?;
        if segname != target_seg {
            continue;
        }
        for s in 0..info.nsects as usize {
            let soff = lc.offset + SEGMENT_COMMAND_64_SIZE + s * SECTION_64_SIZE;
            let sectname = parse_name_16(&macho_bytes[soff..soff + 16]);
            if sectname == target_sect {
                let size_u64 = read_u64(macho_bytes, soff + 40, "sect.size")?;
                let off_u32 = read_u32(macho_bytes, soff + 48, "sect.offset")?;
                let off = off_u32 as usize;
                let size = usize::try_from(size_u64).map_err(|_| MachoError::Truncated("section size"))?;
                let end = off.checked_add(size).ok_or(MachoError::Truncated("section bounds"))?;
                let slice = macho_bytes.get(off..end).ok_or(MachoError::Truncated("section payload"))?;
                return Ok(Some(slice));
            }
        }
    }
    Ok(None)
}

/// Verify all Mach-O invariants, `__K2EMBED,__payload` integrity, and both
/// embedded signed helpers inside a packed standalone macOS daemon.
pub fn verify_packed_daemon<'a>(
    daemon_bytes: &'a [u8],
    expected_ptyd: Option<&[u8]>,
    expected_export: Option<&[u8]>,
    require_code_signature: bool,
) -> Result<EmbeddedBundle<'a>, MachoError> {
    let hdr = parse_header(daemon_bytes)?;
    let page_size = arch_page_size(hdr.cputype, hdr.cpusubtype)?;
    let cmds = parse_load_commands(daemon_bytes, &hdr)?;

    let mut linkedit: Option<SegmentInfo> = None;
    let mut embed_seg: Option<SegmentInfo> = None;
    let mut code_sig: Option<(u64, u64)> = None;
    let mut total_segments: usize = 0;
    let mut last_seg_was_linkedit = false;

    for (idx, &lc) in cmds.iter().enumerate() {
        if lc.cmd == LC_SEGMENT_64 {
            let seg_idx = total_segments;
            total_segments += 1;
            let (segname, info) = parse_segment_64(daemon_bytes, lc, idx, seg_idx)?;
            if segname == "__LINKEDIT" {
                if linkedit.is_some() {
                    return Err(MachoError::DuplicateLinkedit);
                }
                linkedit = Some(info);
                last_seg_was_linkedit = true;
            } else {
                last_seg_was_linkedit = false;
                if segname == SEGMENT_NAME {
                    if embed_seg.is_some() {
                        return Err(MachoError::SegmentLayout("multiple __K2EMBED segments"));
                    }
                    let maxprot = read_u32(daemon_bytes, lc.offset + 56, "embed.maxprot")?;
                    let initprot = read_u32(daemon_bytes, lc.offset + 60, "embed.initprot")?;
                    if maxprot != VM_PROT_READ || initprot != VM_PROT_READ {
                        return Err(MachoError::SegmentLayout("__K2EMBED must be read-only (VM_PROT_READ)"));
                    }
                    if info.fileoff % page_size != 0 || info.vmaddr % page_size != 0 || info.filesize % EMBED_SEGMENT_ALIGN != 0 {
                        return Err(MachoError::SegmentLayout("__K2EMBED is not page-aligned"));
                    }
                    embed_seg = Some(info);
                }
            }
        } else if lc.cmd == LC_CODE_SIGNATURE {
            if code_sig.is_some() {
                return Err(MachoError::DuplicateCodeSignature);
            }
            if lc.size != CODE_SIG_CMD_SIZE {
                return Err(MachoError::InvalidCodeSignature("cmdsize != 16"));
            }
            let off = read_u32(daemon_bytes, lc.offset + 8, "sig.dataoff")? as u64;
            let sz = read_u32(daemon_bytes, lc.offset + 12, "sig.datasize")? as u64;
            code_sig = Some((off, sz));
        }
    }

    let le = linkedit.ok_or(MachoError::MissingLinkedit)?;
    if !last_seg_was_linkedit {
        return Err(MachoError::LinkeditNotLast);
    }
    let emb = embed_seg.ok_or(MachoError::MissingEmbedSection)?;
    if emb.fileoff.checked_add(emb.filesize) != Some(le.fileoff) || emb.vmaddr.checked_add(emb.vmsize) != Some(le.vmaddr) {
        return Err(MachoError::SegmentLayout("__K2EMBED must sit immediately before __LINKEDIT"));
    }
    let le_end = le.fileoff.checked_add(le.filesize).ok_or(MachoError::InvalidLinkedit("filesize overflow"))?;
    if le_end != daemon_bytes.len() as u64 {
        return Err(MachoError::InvalidLinkedit("__LINKEDIT does not end at EOF"));
    }

    if require_code_signature {
        let (sig_off, sig_sz) = code_sig.ok_or(MachoError::MissingCodeSignature)?;
        check_in_linkedit(LC_CODE_SIGNATURE, "dataoff", sig_off, sig_sz, le.fileoff, le_end)?;
        if sig_off + sig_sz != le_end {
            return Err(MachoError::InvalidCodeSignature("LC_CODE_SIGNATURE does not reach EOF"));
        }
    }

    // Verify all __LINKEDIT-referencing load commands point strictly inside relocated __LINKEDIT.
    for &lc in &cmds {
        match lc.cmd {
            LC_SYMTAB => {
                let symoff = read_u32(daemon_bytes, lc.offset + 8, "symtab.symoff")? as u64;
                let nsyms = read_u32(daemon_bytes, lc.offset + 12, "symtab.nsyms")? as u64;
                let stroff = read_u32(daemon_bytes, lc.offset + 16, "symtab.stroff")? as u64;
                let strsize = read_u32(daemon_bytes, lc.offset + 20, "symtab.strsize")? as u64;
                if nsyms > 0 || symoff != 0 {
                    check_in_linkedit(LC_SYMTAB, "symoff", symoff, nsyms * 16, le.fileoff, le_end)?;
                }
                if strsize > 0 || stroff != 0 {
                    check_in_linkedit(LC_SYMTAB, "stroff", stroff, strsize, le.fileoff, le_end)?;
                }
            }
            LC_DYSYMTAB => {
                let pairs: [(&'static str, usize, usize, u64); 6] = [
                    ("tocoff", 32, 36, 8),
                    ("modtaboff", 40, 44, 56),
                    ("extrefsymoff", 48, 52, 4),
                    ("indirectsymoff", 56, 60, 4),
                    ("extreloff", 64, 68, 8),
                    ("locreloff", 72, 76, 8),
                ];
                for (name, off_pos, cnt_pos, elem_sz) in pairs {
                    let off = read_u32(daemon_bytes, lc.offset + off_pos, name)? as u64;
                    let cnt = read_u32(daemon_bytes, lc.offset + cnt_pos, name)? as u64;
                    if cnt > 0 || off != 0 {
                        check_in_linkedit(LC_DYSYMTAB, name, off, cnt * elem_sz, le.fileoff, le_end)?;
                    }
                }
            }
            LC_DYLD_INFO | LC_DYLD_INFO_ONLY => {
                let pairs: [(&'static str, usize); 5] = [
                    ("rebase_off", 8),
                    ("bind_off", 16),
                    ("weak_bind_off", 24),
                    ("lazy_bind_off", 32),
                    ("export_off", 40),
                ];
                for (name, pos) in pairs {
                    let off = read_u32(daemon_bytes, lc.offset + pos, name)? as u64;
                    let sz = read_u32(daemon_bytes, lc.offset + pos + 4, name)? as u64;
                    if sz > 0 || off != 0 {
                        check_in_linkedit(lc.cmd, name, off, sz, le.fileoff, le_end)?;
                    }
                }
            }
            LC_NOTE => {
                if lc.size != 40 {
                    return Err(MachoError::BadLoadCommands("LC_NOTE cmdsize != 40"));
                }
                let off = read_u64(daemon_bytes, lc.offset + 24, "note.offset")?;
                let sz = read_u64(daemon_bytes, lc.offset + 32, "note.size")?;
                if off >= le.fileoff {
                    check_in_linkedit(LC_NOTE, "offset", off, sz, le.fileoff, le_end)?;
                } else if off >= emb.fileoff || (sz > 0 && off.saturating_add(sz) > emb.fileoff) {
                    return Err(MachoError::LinkeditOffsetOutOfBounds { cmd: LC_NOTE, field: "offset", off, size: sz });
                }
            }
            cmd if is_linkedit_data_cmd(cmd) => {
                if lc.size != 16 {
                    return Err(MachoError::BadLoadCommands("linkedit_data_command cmdsize != 16"));
                }
                let dataoff = read_u32(daemon_bytes, lc.offset + 8, "linkedit_data.dataoff")? as u64;
                let datasize = read_u32(daemon_bytes, lc.offset + 12, "linkedit_data.datasize")? as u64;
                if datasize > 0 || dataoff != 0 {
                    check_in_linkedit(cmd, "dataoff", dataoff, datasize, le.fileoff, le_end)?;
                }
                if cmd == LC_DYLD_CHAINED_FIXUPS {
                    validate_chained_fixups(
                        daemon_bytes,
                        dataoff,
                        datasize,
                        &[emb.seg_index, le.seg_index],
                        total_segments,
                    )?;
                }
            }
            _ => {}
        }
    }

    let section = extract_section(daemon_bytes, SEGMENT_NAME, SECTION_NAME)?
        .ok_or(MachoError::MissingEmbedSection)?;
    let bundle = decode_v1(section)?;
    validate_embedded_macho(bundle.ptyd.bytes, hdr.cputype, hdr.cpusubtype, "k2-ptyd")?;
    validate_embedded_macho(bundle.export.bytes, hdr.cputype, hdr.cpusubtype, "k2-export")?;

    if let Some(want) = expected_ptyd {
        if bundle.ptyd.bytes != want {
            return Err(MachoError::ContentMismatch("k2-ptyd"));
        }
    }
    if let Some(want) = expected_export {
        if bundle.export.bytes != want {
            return Err(MachoError::ContentMismatch("k2-export"));
        }
    }

    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{sha256_hex, EmbedKind};

    fn append_u32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    fn append_u64(v: &mut Vec<u8>, x: u64) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    fn make_segment_cmd(
        segname: &str,
        vmaddr: u64,
        vmsize: u64,
        fileoff: u64,
        filesize: u64,
        prot: u32,
        sections: &[(&str, u64, u64, u32)],
    ) -> Vec<u8> {
        let mut c = Vec::new();
        let cmdsize = (SEGMENT_COMMAND_64_SIZE + sections.len() * SECTION_64_SIZE) as u32;
        append_u32(&mut c, LC_SEGMENT_64);
        append_u32(&mut c, cmdsize);
        c.extend_from_slice(&fixed_name_16(segname));
        append_u64(&mut c, vmaddr);
        append_u64(&mut c, vmsize);
        append_u64(&mut c, fileoff);
        append_u64(&mut c, filesize);
        append_u32(&mut c, prot);
        append_u32(&mut c, prot);
        append_u32(&mut c, sections.len() as u32);
        append_u32(&mut c, 0);
        for &(sectname, addr, size, offset) in sections {
            c.extend_from_slice(&fixed_name_16(sectname));
            c.extend_from_slice(&fixed_name_16(segname));
            append_u64(&mut c, addr);
            append_u64(&mut c, size);
            append_u32(&mut c, offset);
            append_u32(&mut c, 4); // align
            append_u32(&mut c, 0); // reloff
            append_u32(&mut c, 0); // nreloc
            append_u32(&mut c, 0); // flags
            append_u32(&mut c, 0);
            append_u32(&mut c, 0);
            append_u32(&mut c, 0);
        }
        c
    }

    fn make_linkedit_data_cmd(cmd: u32, dataoff: u32, datasize: u32) -> Vec<u8> {
        let mut c = Vec::new();
        append_u32(&mut c, cmd);
        append_u32(&mut c, 16);
        append_u32(&mut c, dataoff);
        append_u32(&mut c, datasize);
        c
    }

    /// Build a realistic synthetic 64-bit Mach-O executable (arm64 or x86_64)
    /// containing `__PAGEZERO`, `__TEXT` (`__text`), `__DATA_CONST` (`__got`),
    /// `__LINKEDIT`, `LC_DYLD_CHAINED_FIXUPS`, `LC_DYLD_EXPORTS_TRIE`,
    /// `LC_SYMTAB`, `LC_DYSYMTAB`, `LC_FUNCTION_STARTS`, `LC_DATA_IN_CODE`
    /// (zero-length with non-zero offset, like Apple's linker), `LC_MAIN`,
    /// `LC_UUID`, `LC_DYLD_INFO_ONLY` (optional), and `LC_CODE_SIGNATURE`.
    fn make_synthetic_macho(
        cputype: u32,
        cpusubtype: u32,
        first_text_off: u32,
        with_code_sig: bool,
        with_dyld_info: bool,
        tag: u8,
    ) -> Vec<u8> {
        let page = arch_page_size(cputype, cpusubtype).unwrap();
        let text_vm = 0x1_0000_0000u64;
        let text_sz = page;
        let data_vm = text_vm + text_sz;
        let data_off = text_sz;
        let data_sz = page;
        let le_vm = data_vm + data_sz;
        let le_off = data_off + data_sz;

        // Build realistic __LINKEDIT bytes:
        //   0..64:   dyld_chained_fixups_header + dyld_chained_starts_in_image (seg_count=4, linkedit slot 3 = 0)
        //   64..96:  exports trie
        //   96..112: function starts
        //   112..112: data_in_code (size 0, non-zero offset = le_off + 112!)
        //   112..144: symtab (2 x 16-byte nlist_64)
        //   144..160: indirectsym (4 x 4-byte)
        //   160..224: strtab (64 bytes)
        //   224..256: dyld_info rebase/bind/export (optional)
        //   256..512: ad-hoc code signature (optional)
        let mut le_bytes = vec![0u8; 256];
        // Chained fixups header at 0..28, starts_in_image at 32..52:
        write_u32(&mut le_bytes, 0, 0); // fixups_version = 0
        write_u32(&mut le_bytes, 4, 32); // starts_offset = 32
        write_u32(&mut le_bytes, 32, 4); // seg_count = 4 (__PAGEZERO, __TEXT, __DATA_CONST, __LINKEDIT)
        // seg_info_offset[0..4] = [0, 0, 0, 0]
        le_bytes[64..96].fill(0xA1 ^ tag);
        le_bytes[96..112].fill(0xB2 ^ tag);
        le_bytes[112..144].fill(0xC3 ^ tag);
        le_bytes[144..160].fill(0xD4 ^ tag);
        le_bytes[160..224].fill(b's');
        le_bytes[224..256].fill(0xE5 ^ tag);

        let sig_off = (le_off + 256) as u32;
        let sig_sz = 256u32;
        if with_code_sig {
            let mut sig = vec![0xF6 ^ tag; sig_sz as usize];
            sig[0..4].copy_from_slice(&0xFADE_0CC0u32.to_be_bytes());
            le_bytes.extend_from_slice(&sig);
        }
        let le_filesize = le_bytes.len() as u64;
        let le_vmsize = align_up(le_filesize, page).unwrap();

        let mut cmds: Vec<Vec<u8>> = Vec::new();
        cmds.push(make_segment_cmd("__PAGEZERO", 0, 0x1_0000_0000, 0, 0, 0, &[]));
        cmds.push(make_segment_cmd(
            "__TEXT",
            text_vm,
            text_sz,
            0,
            text_sz,
            5,
            &[("__text", text_vm + first_text_off as u64, 128, first_text_off)],
        ));
        cmds.push(make_segment_cmd(
            "__DATA_CONST",
            data_vm,
            data_sz,
            data_off,
            data_sz,
            3,
            &[("__got", data_vm, 64, data_off as u32)],
        ));
        cmds.push(make_segment_cmd("__LINKEDIT", le_vm, le_vmsize, le_off, le_filesize, 1, &[]));

        cmds.push(make_linkedit_data_cmd(LC_DYLD_CHAINED_FIXUPS, le_off as u32, 64));
        cmds.push(make_linkedit_data_cmd(LC_DYLD_EXPORTS_TRIE, (le_off + 64) as u32, 32));
        cmds.push(make_linkedit_data_cmd(LC_FUNCTION_STARTS, (le_off + 96) as u32, 16));
        // Zero-length LC_DATA_IN_CODE with non-zero offset (matches real ld output).
        cmds.push(make_linkedit_data_cmd(LC_DATA_IN_CODE, (le_off + 112) as u32, 0));

        // LC_SYMTAB (24 bytes)
        let mut symtab = Vec::new();
        append_u32(&mut symtab, LC_SYMTAB);
        append_u32(&mut symtab, 24);
        append_u32(&mut symtab, (le_off + 112) as u32);
        append_u32(&mut symtab, 2);
        append_u32(&mut symtab, (le_off + 160) as u32);
        append_u32(&mut symtab, 64);
        cmds.push(symtab);

        // LC_DYSYMTAB (80 bytes)
        let mut dysym = vec![0u8; 80];
        write_u32(&mut dysym, 0, LC_DYSYMTAB);
        write_u32(&mut dysym, 4, 80);
        write_u32(&mut dysym, 56, (le_off + 144) as u32); // indirectsymoff
        write_u32(&mut dysym, 60, 4); // nindirectsyms
        cmds.push(dysym);

        if with_dyld_info {
            let mut di = vec![0u8; 48];
            write_u32(&mut di, 0, LC_DYLD_INFO_ONLY);
            write_u32(&mut di, 4, 48);
            write_u32(&mut di, 8, (le_off + 224) as u32); // rebase_off
            write_u32(&mut di, 12, 16); // rebase_size
            write_u32(&mut di, 40, (le_off + 240) as u32); // export_off
            write_u32(&mut di, 44, 16); // export_size
            cmds.push(di);
        }

        // LC_MAIN (24 bytes)
        let mut lc_main = Vec::new();
        append_u32(&mut lc_main, LC_MAIN);
        append_u32(&mut lc_main, 24);
        append_u64(&mut lc_main, first_text_off as u64);
        append_u64(&mut lc_main, 0);
        cmds.push(lc_main);

        // LC_UUID (24 bytes)
        let mut uuid = vec![tag; 24];
        write_u32(&mut uuid, 0, LC_UUID);
        write_u32(&mut uuid, 4, 24);
        cmds.push(uuid);

        if with_code_sig {
            cmds.push(make_linkedit_data_cmd(LC_CODE_SIGNATURE, sig_off, sig_sz));
        }

        let sizeofcmds: usize = cmds.iter().map(|c| c.len()).sum();
        assert!(MACH_HEADER_64_SIZE + sizeofcmds <= first_text_off as usize);

        let mut file = vec![0u8; le_off as usize];
        write_u32(&mut file, 0, MH_MAGIC_64);
        write_u32(&mut file, 4, cputype);
        write_u32(&mut file, 8, cpusubtype);
        write_u32(&mut file, 12, MH_EXECUTE);
        write_u32(&mut file, 16, cmds.len() as u32);
        write_u32(&mut file, 20, sizeofcmds as u32);
        write_u32(&mut file, 24, 0x0020_0085); // MH_NOUNDEFS | MH_DYLDLINK | MH_TWOLEVEL | MH_PIE
        write_u32(&mut file, 28, 0);

        let mut pos = MACH_HEADER_64_SIZE;
        for c in cmds {
            file[pos..pos + c.len()].copy_from_slice(&c);
            pos += c.len();
        }
        // Put distinct bytes in __text and __got.
        file[first_text_off as usize..first_text_off as usize + 128].fill(0x90 ^ tag);
        file[data_off as usize..data_off as usize + 64].fill(0x55 ^ tag);
        file.extend_from_slice(&le_bytes);
        file
    }

    #[test]
    fn pack_arm64_strips_sig_injects_k2embed_and_relocates_all_linkedit_commands() {
        let daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x01);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x11);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x22);

        let (packed, report) = inject_k2embed(&daemon, &ptyd, &export).expect("pack arm64");
        assert!(report.stripped_code_signature);
        assert_eq!(report.cpu_type, CPU_TYPE_ARM64);
        assert_eq!(report.embed_fileoff % PAGE_SIZE_ARM64, 0);
        assert_eq!(report.embed_vmaddr % PAGE_SIZE_ARM64, 0);
        assert_eq!(report.embed_filesize % PAGE_SIZE_ARM64, 0);
        assert_eq!(report.linkedit_delta, report.embed_filesize);
        assert_eq!(report.relocated_commands, 7, "LINKEDIT + chained_fixups + exports_trie + fn_starts + data_in_code + symtab + dysymtab");

        // Determinism check: second run produces byte-identical output.
        let (packed2, _) = inject_k2embed(&daemon, &ptyd, &export).expect("pack arm64 2");
        assert_eq!(packed, packed2);

        // Verify packed daemon and extracted bundle.
        let bundle = verify_packed_daemon(&packed, Some(&ptyd), Some(&export), false).expect("verify");
        assert_eq!(bundle.ptyd.bytes, ptyd.as_slice());
        assert_eq!(bundle.ptyd.sha256_hex, sha256_hex(&ptyd));
        assert_eq!(bundle.export.bytes, export.as_slice());
        assert_eq!(bundle.export.sha256_hex, sha256_hex(&export));

        // Verify LC_CODE_SIGNATURE was stripped (must fail when require_code_signature = true).
        assert_eq!(
            verify_packed_daemon(&packed, Some(&ptyd), Some(&export), true),
            Err(MachoError::MissingCodeSignature)
        );

        // Verify __text and __got bytes survived intact.
        assert!(packed[0x1000..0x1080].iter().all(|&b| b == (0x90 ^ 0x01)));
        assert!(packed[0x4000..0x4040].iter().all(|&b| b == (0x55 ^ 0x01)));

        // Verify double-packing is refused cleanly.
        assert_eq!(inject_k2embed(&packed, &ptyd, &export), Err(MachoError::AlreadyEmbedded));
    }

    #[test]
    fn pack_x86_64_with_dyld_info_and_4k_segments() {
        // x86_64 segments are 4 KiB aligned (0x1000, 0x2000), __K2EMBED is 16 KiB aligned in size.
        let daemon = make_synthetic_macho(CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL | 0x8000_0000, 0x800, true, true, 0x03);
        let ptyd = make_synthetic_macho(CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL | 0x8000_0000, 0x800, true, true, 0x33);
        let export = make_synthetic_macho(CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL, 0x800, true, false, 0x44);

        let (packed, report) = inject_k2embed(&daemon, &ptyd, &export).expect("pack x86_64");
        assert_eq!(report.cpu_type, CPU_TYPE_X86_64);
        assert_eq!(report.embed_fileoff, 0x2000);
        assert_eq!(report.embed_filesize % EMBED_SEGMENT_ALIGN, 0);
        assert_eq!(report.relocated_commands, 8, "includes LC_DYLD_INFO_ONLY");

        let bundle = verify_packed_daemon(&packed, Some(&ptyd), Some(&export), false).expect("verify x86_64");
        assert_eq!(bundle.get(EmbedKind::Ptyd).bytes, ptyd.as_slice());
        assert_eq!(bundle.get(EmbedKind::Export).bytes, export.as_slice());
    }

    #[test]
    fn rejects_insufficient_header_padding() {
        // Place __text right after load commands with only 32 bytes of padding.
        let daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x300, true, false, 0x05);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x15);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x25);
        let err = inject_k2embed(&daemon, &ptyd, &export).expect_err("must reject tight header pad");
        assert!(matches!(err, MachoError::InsufficientHeaderPadding { .. }), "got {err:?}");
    }

    #[test]
    fn rejects_unsigned_or_wrong_arch_embedded_helpers() {
        let daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x06);
        let ptyd_ok = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x16);
        let export_unsigned = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, false, false, 0x26);
        let export_x64 = make_synthetic_macho(CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL, 0x1000, true, false, 0x36);

        let err = inject_k2embed(&daemon, &ptyd_ok, &export_unsigned).expect_err("unsigned export");
        assert!(matches!(err, MachoError::InvalidEmbeddedBinary { label: "k2-export", .. }), "got {err:?}");

        let err = inject_k2embed(&daemon, &ptyd_ok, &export_x64).expect_err("wrong arch export");
        assert!(matches!(err, MachoError::InvalidEmbeddedBinary { label: "k2-export", .. }), "got {err:?}");
    }

    #[test]
    fn rejects_unknown_load_command_fail_closed() {
        let mut daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x07);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x17);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x27);

        // Overwrite LC_UUID's cmd id with an unrecognized command id.
        let hdr = parse_header(&daemon).unwrap();
        let cmds = parse_load_commands(&daemon, &hdr).unwrap();
        let uuid = cmds.iter().find(|c| c.cmd == LC_UUID).unwrap();
        write_u32(&mut daemon, uuid.offset, 0x0000_00FE);

        assert_eq!(inject_k2embed(&daemon, &ptyd, &export), Err(MachoError::UnknownLoadCommand(0xFE)));
    }

    #[test]
    fn verify_catches_corrupted_payload_in_packed_macho() {
        let daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x08);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x18);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x28);

        let (mut packed, report) = inject_k2embed(&daemon, &ptyd, &export).expect("pack");
        // Flip 1 byte inside embedded ptyd bytes inside __K2EMBED.
        packed[report.embed_fileoff as usize + 200] ^= 0x01;
        let err = verify_packed_daemon(&packed, None, None, false).expect_err("corrupted payload");
        assert!(matches!(err, MachoError::Format(FormatError::HashMismatch { kind: EmbedKind::Ptyd, .. })), "got {err:?}");
    }

    fn append_load_command(macho: &mut [u8], cmd: &[u8]) {
        let hdr = parse_header(macho).unwrap();
        let pos = MACH_HEADER_64_SIZE + hdr.sizeofcmds as usize;
        macho[pos..pos + cmd.len()].copy_from_slice(cmd);
        write_u32(macho, 16, hdr.ncmds + 1);
        write_u32(macho, 20, hdr.sizeofcmds + cmd.len() as u32);
    }

    #[test]
    fn rejects_code_signature_ending_before_linkedit_eof() {
        let mut daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x09);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x19);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x29);

        let hdr = parse_header(&daemon).unwrap();
        let cmds = parse_load_commands(&daemon, &hdr).unwrap();
        let sig = cmds.iter().find(|c| c.cmd == LC_CODE_SIGNATURE).unwrap();
        let old_sz = read_u32(&daemon, sig.offset + 12, "sig.datasize").unwrap();
        write_u32(&mut daemon, sig.offset + 12, old_sz - 16);

        assert_eq!(
            inject_k2embed(&daemon, &ptyd, &export),
            Err(MachoError::InvalidCodeSignature("does not end at __LINKEDIT EOF"))
        );
    }

    #[test]
    fn rejects_duplicate_code_signature_and_k2embed_in_embedded_helper() {
        let mut helper = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x0A);
        let hdr = parse_header(&helper).unwrap();
        let cmds = parse_load_commands(&helper, &hdr).unwrap();
        let sig = cmds.iter().find(|c| c.cmd == LC_CODE_SIGNATURE).unwrap();
        let sig_cmd = helper[sig.offset..sig.offset + sig.size].to_vec();
        append_load_command(&mut helper, &sig_cmd);

        let err = validate_embedded_macho(&helper, CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, "k2-export")
            .expect_err("duplicate LC_CODE_SIGNATURE in helper must fail");
        assert!(
            matches!(&err, MachoError::InvalidEmbeddedBinary { label: "k2-export", reason } if reason.contains("multiple LC_CODE_SIGNATURE")),
            "got {err:?}"
        );

        let daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x1A);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x2A);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x3A);
        let (mut packed_helper, _) = inject_k2embed(&daemon, &ptyd, &export).expect("pack");
        let sig_off = packed_helper.len() as u32;
        packed_helper.extend_from_slice(&[0xCCu8; 64]);
        let phdr = parse_header(&packed_helper).unwrap();
        let pcmds = parse_load_commands(&packed_helper, &phdr).unwrap();
        let le_lc = pcmds
            .iter()
            .find(|c| c.cmd == LC_SEGMENT_64 && parse_name_16(&packed_helper[c.offset + 8..c.offset + 24]) == "__LINKEDIT")
            .unwrap();
        let le_fsz = read_u64(&packed_helper, le_lc.offset + 48, "le.filesize").unwrap();
        write_u64(&mut packed_helper, le_lc.offset + 48, le_fsz + 64);
        let sig_cmd = make_linkedit_data_cmd(LC_CODE_SIGNATURE, sig_off, 64);
        append_load_command(&mut packed_helper, &sig_cmd);

        let err = validate_embedded_macho(&packed_helper, CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, "k2-ptyd")
            .expect_err("__K2EMBED inside embedded helper must fail");
        assert!(
            matches!(&err, MachoError::InvalidEmbeddedBinary { label: "k2-ptyd", reason } if reason.contains("__K2EMBED")),
            "got {err:?}"
        );
    }

    #[test]
    fn verify_rejects_duplicate_code_signature_and_duplicate_k2embed() {
        let daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x0B);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x1B);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x2B);

        let (packed, _) = inject_k2embed(&daemon, &ptyd, &export).expect("pack");

        // Duplicate LC_CODE_SIGNATURE must be rejected even when require_code_signature is false.
        let mut dup_sig = packed.clone();
        let fake_sig = make_linkedit_data_cmd(LC_CODE_SIGNATURE, dup_sig.len() as u32, 0);
        append_load_command(&mut dup_sig, &fake_sig);
        append_load_command(&mut dup_sig, &fake_sig);
        assert_eq!(verify_packed_daemon(&dup_sig, None, None, false), Err(MachoError::DuplicateCodeSignature));

        // Duplicate __K2EMBED segment must be rejected.
        let mut dup_emb = packed.clone();
        let extra_emb = make_segment_cmd(SEGMENT_NAME, 0, 0, 0, 0, VM_PROT_READ, &[]);
        append_load_command(&mut dup_emb, &extra_emb);
        assert_eq!(
            verify_packed_daemon(&dup_emb, None, None, false),
            Err(MachoError::SegmentLayout("multiple __K2EMBED segments"))
        );
    }

    #[test]
    fn verify_checks_lc_note_and_chained_fixups() {
        let mut daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x0C);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x1C);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x2C);

        // Append a valid LC_NOTE pointing inside __LINKEDIT (le_off + 224, size 16).
        let le_off = PAGE_SIZE_ARM64 * 2;
        let mut note = vec![0u8; 40];
        write_u32(&mut note, 0, LC_NOTE);
        write_u32(&mut note, 4, 40);
        note[8..20].copy_from_slice(b"k2-test-note");
        write_u64(&mut note, 24, le_off + 224);
        write_u64(&mut note, 32, 16);
        append_load_command(&mut daemon, &note);

        let (packed, report) = inject_k2embed(&daemon, &ptyd, &export).expect("pack with LC_NOTE");
        verify_packed_daemon(&packed, Some(&ptyd), Some(&export), false).expect("verify with relocated LC_NOTE");

        // Unrelocated LC_NOTE pointing into __K2EMBED must fail verify_packed_daemon.
        let mut bad_note = packed.clone();
        let hdr = parse_header(&bad_note).unwrap();
        let cmds = parse_load_commands(&bad_note, &hdr).unwrap();
        let note_lc = cmds.iter().find(|c| c.cmd == LC_NOTE).unwrap();
        write_u64(&mut bad_note, note_lc.offset + 24, report.embed_fileoff);
        let err = verify_packed_daemon(&bad_note, None, None, false).expect_err("unrelocated LC_NOTE must fail");
        assert!(matches!(err, MachoError::LinkeditOffsetOutOfBounds { cmd: LC_NOTE, .. }), "got {err:?}");

        // Non-zero chained fixups offset for __K2EMBED (seg_index 3) must fail verify_packed_daemon.
        let mut bad_fixups = packed.clone();
        let cf_lc = cmds.iter().find(|c| c.cmd == LC_DYLD_CHAINED_FIXUPS).unwrap();
        let cf_off = read_u32(&bad_fixups, cf_lc.offset + 8, "cf.dataoff").unwrap() as usize;
        // starts_offset = 32, seg_info_offset[3] is at cf_off + 32 + 4 + 3*4.
        write_u32(&mut bad_fixups, cf_off + 32 + 4 + 3 * 4, 16);
        let err = verify_packed_daemon(&bad_fixups, None, None, false).expect_err("chained fixups on __K2EMBED must fail");
        assert!(matches!(err, MachoError::ChainedFixupsInvalid(_)), "got {err:?}");

        // Unsupported chained fixups version != 0 must fail verify_packed_daemon.
        let mut bad_ver = packed.clone();
        write_u32(&mut bad_ver, cf_off, 1);
        assert_eq!(
            verify_packed_daemon(&bad_ver, None, None, false),
            Err(MachoError::ChainedFixupsInvalid("unsupported fixups_version != 0"))
        );
    }

    #[test]
    fn zero_fills_reserved_code_signature_header_slot() {
        let mut daemon = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, false, false, 0x0D);
        let ptyd = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x1D);
        let export = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x2D);

        // Dirty the entire header padding region before __text with non-zero bytes.
        let hdr = parse_header(&daemon).unwrap();
        let pad_start = MACH_HEADER_64_SIZE + hdr.sizeofcmds as usize;
        daemon[pad_start..0x1000].fill(0xAB);

        let (packed, _) = inject_k2embed(&daemon, &ptyd, &export).expect("pack");
        let new_hdr = parse_header(&packed).unwrap();
        let slot_start = MACH_HEADER_64_SIZE + new_hdr.sizeofcmds as usize;
        let slot_end = slot_start + CODE_SIG_CMD_SIZE;
        assert!(
            packed[slot_start..slot_end].iter().all(|&b| b == 0),
            "reserved 16-byte LC_CODE_SIGNATURE header slot must be zero-filled"
        );
    }

    #[test]
    fn check_header_pad_passes_for_padded_arm64_and_x86_64() {
        for (cpu, sub, text_off) in [
            (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000u32),
            (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL, 0x800u32),
        ] {
            let signed = make_synthetic_macho(cpu, sub, text_off, true, false, 0x31);
            let unsigned = make_synthetic_macho(cpu, sub, text_off, false, false, 0x31);

            let rep_signed = check_header_pad(&signed).expect("padded signed macho");
            let rep_unsigned = check_header_pad(&unsigned).expect("padded unsigned macho");
            assert_eq!(rep_signed.cpu_type, cpu);
            assert!(rep_signed.stripped_code_signature);
            assert!(!rep_unsigned.stripped_code_signature);
            assert_eq!(rep_signed.available, text_off as u64);
            assert_eq!(rep_unsigned.available, text_off as u64);
            assert_eq!(
                rep_signed.needed, rep_unsigned.needed,
                "signed and unsigned builds must require identical header space after LC_CODE_SIGNATURE stripping"
            );
            assert_eq!(rep_signed.slack, rep_signed.available - rep_signed.needed);
            assert_eq!(rep_unsigned.slack, rep_unsigned.available - rep_unsigned.needed);
        }
    }

    #[test]
    fn check_header_pad_rejects_unpadded_bad_magic_and_unknown_load_cmd() {
        let unpadded = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x300, true, false, 0x41);
        let err = check_header_pad(&unpadded).expect_err("unpadded macho must fail");
        assert!(
            matches!(err, MachoError::InsufficientHeaderPadding { need, have } if need > have && have == 0x300),
            "got {err:?}"
        );

        let mut bad_magic = unpadded.clone();
        write_u32(&mut bad_magic, 0, 0xDEAD_BEEF);
        assert_eq!(check_header_pad(&bad_magic), Err(MachoError::NotMacho64(0xDEAD_BEEF)));

        let mut bad_lc = make_synthetic_macho(CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, 0x1000, true, false, 0x42);
        let hdr = parse_header(&bad_lc).unwrap();
        let cmds = parse_load_commands(&bad_lc, &hdr).unwrap();
        let uuid = cmds.iter().find(|c| c.cmd == LC_UUID).unwrap();
        write_u32(&mut bad_lc, uuid.offset, 0x0000_00FE);
        assert_eq!(check_header_pad(&bad_lc), Err(MachoError::UnknownLoadCommand(0xFE)));
    }
}

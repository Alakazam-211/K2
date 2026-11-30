// SPDX-License-Identifier: MIT OR GPL-2.0
//! The committed program objects (`objects/*.k2bprog`), their SHA-256
//! pins, and the patch step that fills in each site before a load.
//!
//! An object is the program's instruction bytes plus its patch table:
//!
//! ```text
//! "K2BPROG1" | name (16 bytes, zero-padded) | n_insns u16 | n_sites u16 | 0u32
//! | n_insns × 8-byte instructions | n_sites × (at u16, opcode u8, what u8)
//! ```
//!
//! `what` is `kind << 5 | index` (kind 1 a map, 2 a struct member offset,
//! 3 a load-time value; the index into [`MapRef::ALL`], [`Field::ALL`] or
//! [`CONSTS`]). The pin covers the whole file, so the table is pinned with
//! the bytes. Before patching, the loader checks every site (the opcode
//! and an empty immediate are where the table says) and every value's
//! range, and that no 64-bit load is left outside the table.

use super::asm::{Const, Field, Insn, MapRef, Patch, Site, ADD64_K, JLT_K, JNE32_K, LD_IMM64, MOV64_K, PSEUDO_MAP_FD};

pub const MAGIC: &[u8; 8] = b"K2BPROG1";
const HEADER: usize = 8 + 16 + 2 + 2 + 4;
/// [`Const`]s by index (their order in the object format; never reorder).
pub const CONSTS: [Const; 2] = [Const::ScopeLevel, Const::HostPtsDev];
/// The largest struct offset a site takes.
pub const MAX_OFFSET: u32 = 0xffff;

/// The committed objects, embedded in the root helper: (name, bytes).
pub const OBJECTS: [(&str, &[u8]); 5] = [
    ("k2b_pty_new", include_bytes!("objects/k2b_pty_new.k2bprog")),
    ("k2b_pty_kill", include_bytes!("objects/k2b_pty_kill.k2bprog")),
    ("k2b_dev", include_bytes!("objects/k2b_dev.k2bprog")),
    ("k2b_unix_conn", include_bytes!("objects/k2b_unix_conn.k2bprog")),
    ("k2b_unix_send", include_bytes!("objects/k2b_unix_send.k2bprog")),
];

/// SHA-256 of each committed object (hex). The root helper loads an object
/// only when its bytes hash to this; a test rebuilds the objects from
/// [`super::progs`] and checks both the bytes and these pins.
pub const SHA256: [(&str, &str); 5] = [
    ("k2b_pty_new", "934807046fdfd4f27f6fb2662f018a96f115de3cf014fc3377a07322e5849154"),
    ("k2b_pty_kill", "dee3fdbdebdc1af332faa4e44652705689df112d07027cf7c66ec07b3bb4d664"),
    ("k2b_dev", "e2344f092b8c2adabfcfc1aa4a1a5ffcef34a2f47ec1616741e3294ca0e15a89"),
    ("k2b_unix_conn", "07ef38ad4faed23528bbf1863b3e16a2b3e9ad31c82eec8cf93a6988dda0cd56"),
    ("k2b_unix_send", "a0397610d39b0f5e41dcf0f1a73f28316444a37914835f3e351eef823b0bed85"),
];

/// The pin for `name`.
pub fn sha256_of(name: &str) -> Option<&'static str> {
    SHA256.iter().find(|(n, _)| *n == name).map(|(_, h)| *h)
}

/// The embedded bytes for `name`.
pub fn object_bytes(name: &str) -> Option<&'static [u8]> {
    OBJECTS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// A parsed object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub name: String,
    pub insns: Vec<Insn>,
    pub sites: Vec<Site>,
}

fn patch_code(p: Patch) -> u8 {
    match p {
        Patch::Map(m) => (1 << 5) | MapRef::ALL.iter().position(|x| *x == m).expect("a known map") as u8,
        Patch::Offset(f) => (2 << 5) | Field::ALL.iter().position(|x| *x == f).expect("a known field") as u8,
        Patch::Value(c) => (3 << 5) | CONSTS.iter().position(|x| *x == c).expect("a known value") as u8,
    }
}

fn patch_of(b: u8) -> Option<Patch> {
    let i = (b & 0x1f) as usize;
    Some(match b >> 5 {
        1 => Patch::Map(*MapRef::ALL.get(i)?),
        2 => Patch::Offset(*Field::ALL.get(i)?),
        3 => Patch::Value(*CONSTS.get(i)?),
        _ => return None,
    })
}

/// The object file for a program.
pub fn encode(name: &str, insns: &[Insn], sites: &[Site]) -> Vec<u8> {
    let mut v = MAGIC.to_vec();
    let mut n = [0u8; 16];
    assert!(name.len() < 16, "a program name fits bpf_prog_info.name");
    n[..name.len()].copy_from_slice(name.as_bytes());
    v.extend_from_slice(&n);
    v.extend_from_slice(&(insns.len() as u16).to_le_bytes());
    v.extend_from_slice(&(sites.len() as u16).to_le_bytes());
    v.extend_from_slice(&[0; 4]);
    for i in insns {
        v.extend_from_slice(&i.to_bytes());
    }
    for s in sites {
        v.extend_from_slice(&s.at.to_le_bytes());
        v.push(s.code);
        v.push(patch_code(s.patch));
    }
    v
}

/// Parse an object; every length is checked.
pub fn decode(b: &[u8]) -> Result<Object, String> {
    if b.len() < HEADER || &b[..8] != MAGIC {
        return Err("not a program object".into());
    }
    let name_raw = &b[8..24];
    let end = name_raw.iter().position(|c| *c == 0).unwrap_or(16);
    if end == 0 || end == 16 || name_raw[end..].iter().any(|c| *c != 0) {
        return Err("bad program name".into());
    }
    let name = std::str::from_utf8(&name_raw[..end]).map_err(|_| "bad program name")?.to_string();
    let n_insns = u16::from_le_bytes([b[24], b[25]]) as usize;
    let n_sites = u16::from_le_bytes([b[26], b[27]]) as usize;
    if b[28..32] != [0; 4] {
        return Err("bad header".into());
    }
    if b.len() != HEADER + n_insns * 8 + n_sites * 4 || n_insns == 0 {
        return Err("bad object length".into());
    }
    let insns = (0..n_insns).map(|i| Insn::from_bytes(&b[HEADER + i * 8..HEADER + i * 8 + 8])).collect();
    let mut sites = Vec::with_capacity(n_sites);
    let at0 = HEADER + n_insns * 8;
    for i in 0..n_sites {
        let s = &b[at0 + i * 4..at0 + i * 4 + 4];
        let patch = patch_of(s[3]).ok_or("an unknown patch kind")?;
        sites.push(Site { at: u16::from_le_bytes([s[0], s[1]]), code: s[2], patch });
    }
    Ok(Object { name, insns, sites })
}

/// What the loader resolved on this box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values {
    pub maps: std::collections::BTreeMap<MapRef, i32>,
    /// Byte offsets; for [`Field::CgroupAncestorAtScopeLevel`] already
    /// `offsetof(ancestors) + 8 * scope level`.
    pub offsets: std::collections::BTreeMap<Field, u32>,
    pub consts: std::collections::BTreeMap<Const, u32>,
}

/// Why a patch was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchError {
    /// A site's index, opcode or registers are not what the table says.
    Site { at: u16, why: &'static str },
    /// An offset outside 0..=[`MAX_OFFSET`].
    OffsetRange { field: Field, offset: u32 },
    /// A value or map the loader didn't resolve.
    Missing(String),
    /// A 64-bit load at an index the table doesn't list.
    Unlisted { at: usize },
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PatchError::Site { at, why } => write!(f, "patch site {at}: {why}"),
            PatchError::OffsetRange { field, offset } => write!(f, "{field:?} offset {offset} out of range"),
            PatchError::Missing(w) => write!(f, "nothing resolved for {w}"),
            PatchError::Unlisted { at } => write!(f, "a 64-bit load at {at} outside the patch table"),
        }
    }
}

/// Check every site, then write the values. Returns the instructions the
/// kernel will be given.
pub fn patch(o: &Object, v: &Values) -> Result<Vec<Insn>, PatchError> {
    let mut out = o.insns.clone();
    let mut listed = std::collections::BTreeSet::new();
    let mut seen = std::collections::BTreeSet::new();
    for s in &o.sites {
        let at = s.at as usize;
        let bad = |why| PatchError::Site { at: s.at, why };
        if !seen.insert(at) {
            return Err(bad("listed twice"));
        }
        let i = *out.get(at).ok_or(bad("past the end"))?;
        if i.code != s.code {
            return Err(bad("the opcode differs from the table"));
        }
        if i.imm != 0 {
            return Err(bad("the immediate is not empty"));
        }
        match s.patch {
            Patch::Map(m) => {
                let next = *out.get(at + 1).ok_or(bad("a 64-bit load without its second half"))?;
                if i.code != LD_IMM64 || i.src() != PSEUDO_MAP_FD || i.off != 0 || next != (Insn { code: 0, regs: 0, off: 0, imm: 0 }) {
                    return Err(bad("not a map load"));
                }
                let fd = *v.maps.get(&m).ok_or_else(|| PatchError::Missing(format!("map {}", m.name())))?;
                out[at].imm = fd;
                listed.insert(at);
            }
            Patch::Offset(f) => {
                if i.code != ADD64_K || i.src() != 0 || i.off != 0 {
                    return Err(bad("not an add of an offset"));
                }
                let off = *v.offsets.get(&f).ok_or_else(|| PatchError::Missing(format!("{f:?}")))?;
                if off > MAX_OFFSET {
                    return Err(PatchError::OffsetRange { field: f, offset: off });
                }
                out[at].imm = off as i32;
            }
            Patch::Value(c) => {
                if !matches!(i.code, MOV64_K | JNE32_K | JLT_K) || i.src() != 0 {
                    return Err(bad("not a move or compare of a value"));
                }
                let val = *v.consts.get(&c).ok_or_else(|| PatchError::Missing(format!("{c:?}")))?;
                // JLT_K and MOV64_K sign-extend the immediate: keep values
                // below 2^31 there. JNE32_K compares 32 bits.
                if i.code != JNE32_K && val > i32::MAX as u32 {
                    return Err(bad("a value too large for a 64-bit compare"));
                }
                out[at].imm = val as i32;
            }
        }
    }
    for (n, i) in o.insns.iter().enumerate() {
        if i.code == LD_IMM64 && !listed.contains(&n) {
            return Err(PatchError::Unlisted { at: n });
        }
    }
    Ok(out)
}

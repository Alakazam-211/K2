//! Dictionaries (`DICTIONARY`, and the one with a default entry) and extension records
//! (`XRECORD`).
//!
//! A dictionary is its entries' names in the data (or string) stream and their objects, by
//! handle, in the handle stream, in the same order; one with a default entry names it last.
//!
//! An extension record holds its items as a run of bytes: each item a group code (`RS`) and
//! its value, typed by the group code's range as in DXF ([`value_type`]): a text (before 2007
//! its length as a short and its code page as a byte, then the bytes, as the public samples
//! have it where the specification gives the length as a byte; from 2007 its length in
//! characters as a short, then two bytes each), a point (three doubles), a real (a double),
//! integers of 1, 2, 4 or 8 bytes. An item whose group code types it as none of these
//! (handles, binary chunks, a code no range names) is where the read stops: it and everything
//! after it are kept whole, as bytes ([`Xrecord::tail`]). Its handles after the common ones
//! are its objects' handles, as many as the handle stream holds.
//!
//! From the specification's sections on the DICTIONARY, DICTIONARYWDFLT and XRECORD objects,
//! as facts, and the group codes' value types from the DXF reference read as a specification;
//! our own code.

use crate::error::{DwgError, BAD_VALUE};
use crate::frame::{cp1252, object_common, Obj, ObjCommon};
use crate::mutant;
use crate::raw::RawBits;

const NEXT: &str = "the file is damaged: open a copy the app that made it saves again";

fn bad(why: impl Into<String>, at: usize) -> DwgError {
    DwgError::new(BAD_VALUE, why, NEXT).at(at)
}

/// A dictionary: its flags and its entries (a name and the entry's object, by handle) in
/// order; a dictionary with a default entry names it.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Dictionary {
    pub common: ObjCommon,
    /// The cloning flag (DXF `281`).
    pub cloning: u16,
    /// The hard owner flag (DXF `280`).
    pub hard_owner: u8,
    pub entries: Vec<(String, Option<u64>)>,
    /// The default entry (DXF `340`), for a dictionary with one.
    pub default: Option<u64>,
}

/// Reads a dictionary; `with_default`: the kind with a default entry.
pub fn dictionary(o: &mut Obj<'_>, with_default: bool) -> Result<Dictionary, DwgError> {
    let common = object_common(o)?;
    let n = o.d.bl()? as usize;
    // each entry's object is a handle, 8 bits at least
    if n.saturating_mul(8) > o.hs.left() {
        return Err(bad(
            "more dictionary entries than the handle stream holds",
            o.hs.pos() / 8,
        ));
    }
    let cloning = o.d.bs()?;
    let hard_owner = o.d.rc()?;
    let mut names = Vec::with_capacity(n);
    for _ in 0..n {
        names.push(o.tv()?);
    }
    o.finish()?;
    let mut entries = Vec::with_capacity(n);
    for name in names {
        entries.push((name, o.h()?));
    }
    let default = if with_default && !mutant::active("DictionaryDefaultIgnored") {
        o.h()?
    } else {
        None
    };
    Ok(Dictionary {
        common,
        cloning,
        hard_owner,
        entries,
        default,
    })
}

/// The value types an extension record's items take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValueType {
    Text,
    /// Three doubles.
    Point,
    /// A double.
    Real,
    /// One byte: an 8-bit integer or a flag.
    I8,
    I16,
    I32,
    I64,
}

/// The value type of group code `code` in an extension record, by the code's range as in DXF:
/// `None` for a code this reader keeps whole (handles, binary chunks, a code no range names).
pub fn value_type(code: i16) -> Option<ValueType> {
    use ValueType::*;
    Some(match code {
        0..=4 | 6..=9 | 100 | 102 | 300..=309 | 410..=419 | 430..=439 | 470..=479 | 999 => Text,
        1000..=1003 => Text,
        10..=18 | 110..=112 | 210 | 1010..=1013 => Point,
        19..=59 | 113..=149 | 211..=239 | 460..=469 | 1014..=1059 => Real,
        60..=79 | 170..=179 | 270..=279 | 370..=389 | 400..=409 | 1060..=1070 => I16,
        280..=299 if !mutant::active("XrecordBytesAsShorts") => I8,
        280..=299 => I16,
        90..=99 | 420..=429 | 440..=459 | 1071 => I32,
        160..=169 => I64,
        _ => return None,
    })
}

/// An extension record item's value.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum XValue {
    Text(String),
    Point([f64; 3]),
    Real(f64),
    I8(u8),
    I16(i16),
    I32(i32),
    I64(i64),
}

/// An extension record: its cloning flag, its items in order, the bytes from the first item
/// this reader keeps whole, and its objects' handles.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Xrecord {
    pub common: ObjCommon,
    /// The cloning flag (DXF `280`).
    pub cloning: u16,
    /// The items, by group code.
    pub items: Vec<(i16, XValue)>,
    /// From the first item whose group code this reader doesn't type, to the items' end: kept
    /// whole (empty when every item was read).
    pub tail: RawBits,
    /// Its objects' handles, after the common ones, as many as the handle stream holds.
    pub objects: Vec<Option<u64>>,
}

/// `n` bytes of `b` at `*i`, moving past them; `None` when `b` is shorter.
fn take<'b>(b: &'b [u8], i: &mut usize, n: usize) -> Option<&'b [u8]> {
    let s = b.get(*i..i.checked_add(n)?)?;
    *i += n;
    Some(s)
}

fn f64_at(b: &[u8], i: &mut usize) -> Option<f64> {
    Some(f64::from_le_bytes(take(b, i, 8)?.try_into().ok()?))
}

/// One item's value of type `t` at `*i` in `b`, for a file whose texts are two bytes a
/// character (`wide`, 2007 and later); `None` when `b` ends first.
fn value(b: &[u8], i: &mut usize, t: ValueType, wide: bool) -> Option<XValue> {
    Some(match t {
        ValueType::Text if wide => {
            let n = usize::from(u16::from_le_bytes(take(b, i, 2)?.try_into().ok()?));
            let units: Vec<u16> = take(b, i, n.checked_mul(2)?)?
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            XValue::Text(String::from_utf16_lossy(&units))
        }
        ValueType::Text => {
            // its length as a short, then its code page as a byte: the specification gives the length
            // as a byte, but the public samples' 2004 records read only so (every item to the end)
            let n = if mutant::active("XrecordTextLengthByte") {
                usize::from(take(b, i, 1)?[0])
            } else {
                usize::from(u16::from_le_bytes(take(b, i, 2)?.try_into().ok()?))
            };
            take(b, i, 1)?;
            let s: String = take(b, i, n)?.iter().map(|&c| char::from(c)).collect();
            XValue::Text(cp1252(&s))
        }
        ValueType::Point if mutant::active("XrecordPointAsReal") => XValue::Real(f64_at(b, i)?),
        ValueType::Point => XValue::Point([f64_at(b, i)?, f64_at(b, i)?, f64_at(b, i)?]),
        ValueType::Real => XValue::Real(f64_at(b, i)?),
        ValueType::I8 => XValue::I8(take(b, i, 1)?[0]),
        ValueType::I16 => XValue::I16(i16::from_le_bytes(take(b, i, 2)?.try_into().ok()?)),
        ValueType::I32 => XValue::I32(i32::from_le_bytes(take(b, i, 4)?.try_into().ok()?)),
        ValueType::I64 => XValue::I64(i64::from_le_bytes(take(b, i, 8)?.try_into().ok()?)),
    })
}

/// Reads an extension record.
pub fn xrecord(o: &mut Obj<'_>) -> Result<Xrecord, DwgError> {
    let common = object_common(o)?;
    let n = o.d.bl()? as usize;
    if n.saturating_mul(8) > o.d.left() {
        return Err(bad(
            "an extension record's bytes past its data",
            o.d.pos() / 8,
        ));
    }
    let mut bytes = Vec::with_capacity(n);
    for _ in 0..n {
        bytes.push(o.d.rc()?);
    }
    let cloning = o.d.bs()?;
    o.finish()?;
    let wide = o.ver.strings();
    let (mut items, mut i) = (Vec::new(), 0usize);
    while i < bytes.len() {
        let at = i;
        let Some(code) = take(&bytes, &mut i, 2).map(|c| i16::from_le_bytes([c[0], c[1]])) else {
            i = at;
            break;
        };
        match value_type(code).and_then(|t| value(&bytes, &mut i, t, wide)) {
            Some(v) => items.push((code, v)),
            None => {
                i = at;
                break;
            }
        }
    }
    let rest = bytes[i..].to_vec();
    let tail = RawBits::new(rest.len() * 8, rest);
    let mut objects = Vec::new();
    if !mutant::active("XrecordObjectsSkipped") {
        // a handle is 8 bits at least; fewer left is the padding
        while o.hs.left() >= 8 {
            objects.push(o.h()?);
        }
    }
    Ok(Xrecord {
        common,
        cloning,
        items,
        tail,
        objects,
    })
}

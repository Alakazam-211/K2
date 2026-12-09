//! What the specification leaves undefined, kept as it is: a run of bits with its length, never
//! read as fields. An object of a kind whose fields the specification doesn't give is read for
//! its common data, then its data, string and handle streams are kept whole ([`RawObject`]).
//!
//! From the specification's chapter on the common non-entity object format, as facts; our own
//! code.

use crate::bits::Bits;
use crate::error::{DwgError, BAD_VALUE};
use crate::frame::{object_common, Obj, ObjCommon};
use crate::mutant;

const NEXT: &str = "the file is damaged: open a copy the app that made it saves again";

/// A run of bits, most significant first; the last byte is padded with zero bits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RawBits {
    /// How many bits.
    pub len: usize,
    pub bytes: Vec<u8>,
}

impl RawBits {
    /// The bits of `bytes`, `len` of them.
    pub fn new(len: usize, bytes: Vec<u8>) -> Self {
        RawBits { len, bytes }
    }
}

/// The next `n` bits of `b`, kept as they are.
pub(crate) fn take(b: &mut Bits<'_>, n: usize) -> Result<RawBits, DwgError> {
    if n > b.left() {
        return Err(DwgError::new(
            BAD_VALUE,
            format!("{n} bits wanted, {} left", b.left()),
            NEXT,
        )
        .at(b.pos() / 8));
    }
    let mut bytes = Vec::with_capacity(n.div_ceil(8));
    let mut left = n;
    while left > 0 {
        let k = left.min(8) as u32;
        bytes.push((b.bits(k)? << (8 - k)) as u8);
        left -= k as usize;
    }
    Ok(RawBits { len: n, bytes })
}

/// An object whose kind's fields the specification doesn't give: its common data, then the
/// rest of its data stream (to the data's end), of its string stream (2007 and later) and of
/// its handle stream (its padding included), each kept whole.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct RawObject {
    pub common: ObjCommon,
    pub data: RawBits,
    pub strings: RawBits,
    pub handles: RawBits,
}

/// Reads object `o` as a [`RawObject`].
pub fn raw_object(o: &mut Obj<'_>) -> Result<RawObject, DwgError> {
    let common = object_common(o)?;
    let gap = o.gap();
    let n = usize::try_from(gap).map_err(|_| {
        DwgError::new(
            BAD_VALUE,
            "an object's common data past its data's end",
            NEXT,
        )
        .at(o.d.pos() / 8)
    })?;
    let n = if mutant::active("RawDataShort") {
        n.saturating_sub(1)
    } else {
        n
    };
    let data = take(&mut o.d, n)?;
    let strings = match o.strings_mut() {
        Some(s) => {
            let k = s.left();
            take(s, k)?
        }
        None => RawBits::default(),
    };
    let k = o.hs.left();
    let handles = take(&mut o.hs, k)?;
    Ok(RawObject {
        common,
        data,
        strings,
        handles,
    })
}

/// Annotative context data (2010 and later): the context data every such object begins with
/// (its version, whether its extension dictionary has a file, whether it is the default), then
/// the fields of its own kind, which the specification doesn't give, kept whole.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ContextData {
    pub version: u16,
    pub has_file: bool,
    pub default: bool,
    /// The common data, and the rest of the streams kept whole.
    pub rest: RawObject,
}

/// Reads annotative context data: before 2010 (where the specification gives no context data)
/// the whole object is kept as a [`RawObject`].
pub fn context_data(o: &mut Obj<'_>) -> Result<ContextData, DwgError> {
    if o.ver < crate::frame::Ver::R2010 {
        return Ok(ContextData {
            rest: raw_object(o)?,
            ..ContextData::default()
        });
    }
    let common = object_common(o)?;
    let version = o.d.bs()?;
    let has_file = o.d.b()?;
    let default = if mutant::active("ContextDefaultSkipped") {
        false
    } else {
        o.d.b()?
    };
    let mut rest = rest_of(o)?;
    rest.common = common;
    Ok(ContextData {
        version,
        has_file,
        default,
        rest,
    })
}

/// The rest of an object's data (to its data's end), string and handle streams, kept whole.
fn rest_of(o: &mut Obj<'_>) -> Result<RawObject, DwgError> {
    let n = usize::try_from(o.gap()).map_err(|_| {
        DwgError::new(BAD_VALUE, "an object's read past its data's end", NEXT).at(o.d.pos() / 8)
    })?;
    let data = take(&mut o.d, n)?;
    let strings = match o.strings_mut() {
        Some(s) => {
            let k = s.left();
            take(s, k)?
        }
        None => RawBits::default(),
    };
    let k = o.hs.left();
    let handles = take(&mut o.hs, k)?;
    Ok(RawObject {
        common: ObjCommon::default(),
        data,
        strings,
        handles,
    })
}

/// What a read kept whole from where the fields it reads end: the rest of the object's data
/// stream (to the data's end), of its string stream (2007 and later) and of its handle stream
/// (its padding included).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tail {
    pub data: RawBits,
    pub strings: RawBits,
    pub handles: RawBits,
}

/// The rest of the object from where the read stands, kept whole; refused when the read
/// already stands past the data's end.
pub(crate) fn tail(o: &mut Obj<'_>) -> Result<Tail, DwgError> {
    let r = rest_of(o)?;
    Ok(Tail {
        data: r.data,
        strings: r.strings,
        handles: r.handles,
    })
}

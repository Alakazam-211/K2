//! Fields (`FIELD`), the field list (`FIELDLIST`), and the value a field holds ([`Value`]).
//!
//! A field: its evaluator and code, its child fields and the objects it refers to (by handle,
//! in that order after the common handles), before 2007 its format, its evaluation options and
//! state, its error, its value, its value string, and its child values by key. A value's data
//! is read by its type; a type whose layout the specification doesn't give (a buffer, a
//! result buffer, a type no list names; from 2007, a text) is where the read stops: the rest of
//! the object's data, string and handle streams is kept whole ([`Field::tail`], with the
//! type it stopped at: [`Field::stopped_at`]).
//!
//! From the specification's sections on the FIELD and FIELDLIST objects and on the value they
//! hold, as facts; our own code.

use crate::error::{DwgError, BAD_VALUE};
use crate::frame::{object_common, Obj, ObjCommon};
use crate::mutant;
use crate::raw::{tail, Tail};

const NEXT: &str = "the file is damaged: open a copy the app that made it saves again";

fn bad(why: impl Into<String>, at: usize) -> DwgError {
    DwgError::new(BAD_VALUE, why, NEXT).at(at)
}

/// A value's data, by its type.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ValueData {
    /// No data: an unknown type (`0`), or a general value's type from 2007.
    None,
    /// A long (`1`), or the unknown type's long.
    Long(u32),
    Double(f64),
    Text(String),
    /// A date (`8`), a point (`16`), a 3D point (`32`) or a general value (`512`): its bytes, as
    /// many as it declares.
    Bytes(Vec<u8>),
    /// An object (`64`), by handle.
    Object(Option<u64>),
}

/// A value: its flags (2007 and later), its type and data, its unit type, format and value
/// string (2007 and later).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Value {
    pub flags: u32,
    pub data_type: u32,
    pub data: ValueData,
    pub unit_type: u32,
    pub format: String,
    pub text: String,
}

/// Reads a value (a field's, a table content's, custom data's): `Ok(Err(type))` where the read
/// stops at it: a type whose layout the specification doesn't give, or (from 2007) a text.
pub(crate) fn value(o: &mut Obj<'_>) -> Result<Result<Value, u32>, DwgError> {
    let modern = o.ver.strings();
    let flags = if modern { o.d.bl()? } else { 0 };
    let data_type = o.d.bl()?;
    let general = modern && flags & 1 != 0;
    let bytes = |o: &mut Obj<'_>| -> Result<ValueData, DwgError> {
        let n = o.d.bl()? as usize;
        if n.saturating_mul(8) > o.d.left() {
            return Err(bad("a value's data past its object", o.d.pos() / 8));
        }
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(o.d.rc()?);
        }
        Ok(ValueData::Bytes(v))
    };
    let data = if general {
        ValueData::None
    } else {
        match data_type {
            0 | 1 => ValueData::Long(o.d.bl()?),
            2 => ValueData::Double(o.d.bd()?),
            4 if !modern || mutant::active("FieldTextReadAsText") => ValueData::Text(o.tv()?),
            // from 2007 a text value isn't laid out as the specification gives it (a text in the
            // string stream): in a field and in a table content's cells alike, that reading
            // doesn't end at the object's data end and no other the specification allows does;
            // so the read stops at its type and the rest is kept whole, never read as fields
            4 => return Ok(Err(data_type)),
            8 | 16 | 32 => bytes(o)?,
            64 => ValueData::Object(o.h()?),
            512 if modern => bytes(o)?,
            _ => {
                if mutant::active("FieldTailLate") {
                    o.d.bl()?;
                }
                return Ok(Err(data_type));
            }
        }
    };
    let (unit_type, format, text) = if modern {
        (o.d.bl()?, o.tv()?, o.tv()?)
    } else {
        (0, String::new(), String::new())
    };
    Ok(Ok(Value {
        flags,
        data_type,
        data,
        unit_type,
        format,
        text,
    }))
}

/// A field.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Field {
    pub common: ObjCommon,
    pub evaluator: String,
    pub code: String,
    /// Its child fields, by handle.
    pub children: Vec<Option<u64>>,
    /// The objects it refers to, by handle.
    pub objects: Vec<Option<u64>>,
    /// Its format (before 2007; from 2007 the value holds it).
    pub format: String,
    pub evaluation_options: u32,
    pub filing_options: u32,
    pub state: u32,
    pub evaluation_status: u32,
    pub error_code: u32,
    pub error_message: String,
    /// Its value: `None` when the read stopped at it.
    pub value: Option<Value>,
    pub value_string: String,
    pub value_string_length: u32,
    /// Its child values by key, up to where the read stopped.
    pub child_values: Vec<(String, Value)>,
    /// From where the read stopped, kept whole (`None` when everything was read).
    pub tail: Option<Tail>,
    /// The data type of the value the read stopped at (`None` when everything was read).
    pub stopped_at: Option<u32>,
}

/// `n` handles, refused when the handle stream can't hold them (8 bits each at least).
fn handles(o: &mut Obj<'_>, n: usize) -> Result<Vec<Option<u64>>, DwgError> {
    if n.saturating_mul(8) > o.hs.left() {
        return Err(bad(
            "more handles than the handle stream holds",
            o.hs.pos() / 8,
        ));
    }
    (0..n).map(|_| o.h()).collect()
}

/// Reads a field.
pub fn field(o: &mut Obj<'_>) -> Result<Field, DwgError> {
    let common = object_common(o)?;
    let evaluator = o.tv()?;
    let code = o.tv()?;
    let nc = o.d.bl()? as usize;
    let children = handles(o, nc)?;
    let no = o.d.bl()? as usize;
    let objects = handles(o, no)?;
    let format = if o.ver.strings() {
        String::new()
    } else {
        o.tv()?
    };
    let evaluation_options = o.d.bl()?;
    let filing_options = o.d.bl()?;
    let state = o.d.bl()?;
    let evaluation_status = o.d.bl()?;
    let error_code = o.d.bl()?;
    let error_message = o.tv()?;
    let mut f = Field {
        common,
        evaluator,
        code,
        children,
        objects,
        format,
        evaluation_options,
        filing_options,
        state,
        evaluation_status,
        error_code,
        error_message,
        value: None,
        value_string: String::new(),
        value_string_length: 0,
        child_values: Vec::new(),
        tail: None,
        stopped_at: None,
    };
    let v = match value(o)? {
        Ok(v) => v,
        Err(ty) => {
            f.stopped_at = Some(ty);
            f.tail = Some(tail(o)?);
            return Ok(f);
        }
    };
    f.value = Some(v);
    f.value_string = o.tv()?;
    // the specification gives this as a text; the group code (98) is an integer's
    f.value_string_length = if mutant::active("FieldValueLengthAsText") {
        o.tv()?.len() as u32
    } else {
        o.d.bl()?
    };
    let n = o.d.bl()? as usize;
    // a key and a value take 10 bits at least
    if n.saturating_mul(10) > o.d.left() + o.strings_left() {
        return Err(bad(
            "more child values than the object holds",
            o.d.pos() / 8,
        ));
    }
    for _ in 0..n {
        let key = o.tv()?;
        match value(o)? {
            Ok(v) => f.child_values.push((key, v)),
            Err(ty) => {
                f.stopped_at = Some(ty);
                f.tail = Some(tail(o)?);
                return Ok(f);
            }
        }
    }
    o.finish()?;
    Ok(f)
}

/// The field list: its fields, by handle.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct FieldList {
    pub common: ObjCommon,
    /// A flag the specification leaves unnamed.
    pub flag: bool,
    pub fields: Vec<Option<u64>>,
}

/// Reads the field list.
pub fn field_list(o: &mut Obj<'_>) -> Result<FieldList, DwgError> {
    let common = object_common(o)?;
    let n = o.d.bl()? as usize;
    let flag = if mutant::active("FieldListFlagSkipped") {
        false
    } else {
        o.d.b()?
    };
    o.finish()?;
    let fields = handles(o, n)?;
    Ok(FieldList {
        common,
        flag,
        fields,
    })
}

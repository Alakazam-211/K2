//! The layer verbs: `layer add`, `layer set` and `layer rename`. Each writes the LAYER table's
//! records as the other verbs write entities: value lines replaced, whole pairs inserted in the
//! file's style, a new record's handle above every handle and `$HANDSEED` raised past it. A
//! rename writes every reference to the old name with it, or refuses (`DXF-E032`) when one is
//! in a place the pack can't write.
//!
//! The rules, the same for a person and an agent:
//! - a name is 1 to 255 bytes as written, no space at either end, no control character and
//!   none of `< > / \ " : ; ? * | , =` and the backquote (`DXF-E035`), in the file's code page
//!   (`DXF-E033`), and no other layer's (case-insensitive, `DXF-E030`);
//! - `0`, `Defpoints` and an external reference's layers keep their names (`DXF-E031`); an
//!   external reference's layer isn't changed at all (`DXF-E042`);
//! - the current layer (`$CLAYER`) isn't frozen (`DXF-E034`); it may be turned off.

use std::collections::BTreeSet;

use k2_mpc_cad_model::args::{self, Spec};

use super::check::{Intent, Want};
use super::ops::{data_pairs, first, int_like, int_of, ltype_arg, own, raise_seed};
use super::write::Writer;
use super::{encode_name, Cx, Out};
use crate::error::{
    CadError, AMBIGUOUS, CURRENT_LAYER, EXTERNAL_REFERENCE, HANDLES_OFF, LAYER_MISSING,
    NAME_INVALID, NAME_PROTECTED, NAME_REF_UNKNOWN, NAME_TAKEN, TABLE_ENTRY_MISSING,
};
use crate::merge::{unit_id, unit_key, UnitKey};
use crate::structure::{Structure, Unit};
use crate::{codes, handle, mutant};

/// The characters a layer name can't hold, beside control characters.
const NAME_FORBIDDEN: [char; 13] = [
    '<', '>', '/', '\\', '"', ':', ';', '?', '*', '|', ',', '=', '`',
];

/// The lineweights a layer may have, in hundredths of a millimetre (and `-3`, the default).
const LINEWEIGHTS: [i64; 25] = [
    -3, 0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158,
    200, 211,
];

/// The order a layer record writes its facts in, for a pair a change inserts.
const RECORD_ORDER: [i32; 11] = [2, 70, 62, 420, 430, 6, 290, 370, 390, 347, 348];

/// Why `v` isn't a layer name the format allows, refused (`DXF-E035`); `len` is its length as
/// the file would write it.
pub(crate) fn name_rules(v: &str, len: usize) -> Result<(), CadError> {
    let bad = |why: &str| {
        CadError::new(
            NAME_INVALID,
            format!("{v:?} isn't a layer name the format allows: {why}"),
            "give a name of 1 to 255 bytes, no space at either end, without < > / \\ \" : ; ? * | , = or a backquote",
        )
    };
    if v.is_empty() {
        return Err(bad("it is empty"));
    }
    if v.trim() != v {
        return Err(bad("a space at an end"));
    }
    if v.chars()
        .any(|c| c.is_control() || NAME_FORBIDDEN.contains(&c))
    {
        return Err(bad("a character it can't hold"));
    }
    if len > 255 {
        return Err(bad("over 255 bytes"));
    }
    Ok(())
}

/// `v` as a new layer name, written as the file writes text (module docs).
fn layer_name(cx: &Cx<'_, '_>, v: &str) -> Result<Vec<u8>, CadError> {
    name_rules(v, 0)?;
    let enc = encode_name(cx, v)?;
    name_rules(v, enc.len())?;
    Ok(enc)
}

/// The layer `word` names (its name, case-insensitive, or `@h:HANDLE`): its index in the
/// drawing's layers, which is its record's in the LAYER table.
fn layer_of(cx: &Cx<'_, '_>, word: &str) -> Result<usize, CadError> {
    let layers = &cx.doc.layers;
    let found: Vec<usize> = if word.starts_with("@h:") {
        let h = handle::from_addr(word);
        (0..layers.len())
            .filter(|&i| h.is_some() && layers[i].handle == h)
            .collect()
    } else {
        (0..layers.len())
            .filter(|&i| layers[i].name.eq_ignore_ascii_case(word))
            .collect()
    };
    match found.as_slice() {
        [i] => Ok(*i),
        [] => Err(CadError::new(
            LAYER_MISSING,
            format!("the drawing has no layer {word:?}"),
            "`layer list` lists the drawing's layers; `layer add NAME` adds one",
        )),
        _ => Err(CadError::new(
            AMBIGUOUS,
            format!("{} layers are named {word:?}", found.len()),
            "name the layer by its address (@h:HANDLE, from `layer list`)",
        )),
    }
}

/// The LAYER table: its records, and its own handle.
fn table<'s>(cx: &'s Cx<'_, '_>) -> Result<(&'s crate::structure::Table, u64), CadError> {
    let t = cx.s.table("LAYER").filter(|t| t.closed).ok_or_else(|| {
        CadError::new(
            LAYER_MISSING,
            "the drawing has no layer table",
            "save the drawing again in the app",
        )
    })?;
    let h = own(cx.s, &t.head).ok_or_else(|| {
        CadError::new(
            HANDLES_OFF,
            "the drawing's layer table has no handle",
            "save the drawing again in the app (it gives every object a handle)",
        )
    })?;
    Ok((t, h))
}

/// `--color N` for a layer: 1 to 255 (a layer is never by layer or by block; off is `--off`).
fn color_arg(sp: &Spec, v: &str) -> Result<i64, CadError> {
    v.parse::<i64>()
        .ok()
        .filter(|n| (1..=255).contains(n))
        .ok_or_else(|| args::usage(sp, "--color takes 1 to 255 (--off turns a layer off)"))
}

/// `--lineweight N`: one of the format's lineweights in hundredths of a millimetre, or
/// `default` (-3).
fn lineweight_arg(sp: &Spec, v: &str) -> Result<i64, CadError> {
    if v.eq_ignore_ascii_case("default") {
        return Ok(-3);
    }
    v.parse::<i64>()
        .ok()
        .filter(|n| LINEWEIGHTS.contains(n))
        .ok_or_else(|| {
            args::usage(
                sp,
                "--lineweight takes default or one of 0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158, 200, 211 (hundredths of a millimetre)",
            )
        })
}

/// `--ltype NAME` for a layer: a linetype of the drawing's table, as the table spells it (never
/// by layer or by block).
fn ltype_of(cx: &Cx<'_, '_>, sp: &Spec, v: &str) -> Result<String, CadError> {
    let t = ltype_arg(cx.s, v)?;
    if t == "ByLayer" || t == "ByBlock" {
        return Err(args::usage(
            sp,
            "a layer's linetype is one of the drawing's linetypes, never by layer or by block",
        ));
    }
    Ok(t)
}

/// The current layer's name (`$CLAYER`; `0` when the header names none).
fn current(s: &Structure<'_>) -> String {
    s.var_value("$CLAYER", 8)
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|| "0".into())
}

fn rank(c: i32) -> usize {
    RECORD_ORDER
        .iter()
        .position(|&x| x == c)
        .unwrap_or(RECORD_ORDER.len())
}

/// Code `c` of layer record `u` holds `value`: replaced where it is (its width kept for a
/// number), else inserted in the record's order.
fn put(w: &mut Writer<'_, '_>, s: &Structure<'_>, u: &Unit, c: i32, value: &[u8], num: bool) {
    let data = data_pairs(s, u);
    if let Some(&p) = data.iter().find(|&&p| s.tok.pairs[p].code == c) {
        let v = if num {
            let n = String::from_utf8_lossy(value).parse::<i64>().unwrap_or(0);
            int_like(s.tok.value(p), n)
        } else {
            value.to_vec()
        };
        w.set_value(p, &v);
        return;
    }
    let r = rank(c);
    let at = data
        .iter()
        .find(|&&p| rank(s.tok.pairs[p].code) > r && s.tok.pairs[p].code != 100)
        .copied()
        .or_else(|| data.last().map(|p| p + 1))
        .unwrap_or(u.end);
    w.insert_before(at, &[(c, value.to_vec())]);
}

/// Code `c` of layer record `u` removed, where it is.
fn drop_code(w: &mut Writer<'_, '_>, s: &Structure<'_>, u: &Unit, c: i32) {
    if let Some(p) = data_pairs(s, u)
        .into_iter()
        .find(|&p| s.tok.pairs[p].code == c)
    {
        w.remove(p, p + 1);
    }
}

// ---------------------------------------------------------------------------------------------
// layer add
// ---------------------------------------------------------------------------------------------

const LAYER_ADD: Spec = Spec {
    verb: "layer add",
    valued: &["--color", "--ltype", "--lineweight"],
    bare: &[],
    words: true,
};

/// `layer add NAME [--color N] [--ltype NAME] [--lineweight N]`: a new layer record after the
/// table's last, on, thawed and unlocked; colour 7, the drawing's `Continuous` and the default
/// lineweight unless given. Its plot style and material pointers are layer `0`'s (the
/// drawing's defaults), when it has them.
pub(crate) fn layer_add(
    cx: &Cx<'_, '_>,
    w: &mut Writer<'_, '_>,
    it: &mut Intent,
    out: &mut Out,
    a: &[&str],
) -> Result<(), CadError> {
    let sp = &LAYER_ADD;
    let args = sp.parse(a)?;
    let [name] = args.words.as_slice() else {
        return Err(args::usage(sp, "layer add takes one name"));
    };
    let enc = layer_name(cx, name)?;
    if let Some(i) = cx.doc.layer_named(name) {
        return Err(CadError::new(
            NAME_TAKEN,
            format!("layer {:?} has that name", cx.doc.layers[i].name),
            "`layer list` lists the drawing's layers; give a name none has",
        ));
    }
    let color = args
        .get("--color")
        .map(|v| color_arg(sp, v))
        .transpose()?
        .unwrap_or(7);
    let ltype = match args.get("--ltype") {
        Some(v) => ltype_of(cx, sp, v)?,
        None => ltype_of(cx, sp, "Continuous").map_err(|_| {
            CadError::new(
                TABLE_ENTRY_MISSING,
                "the drawing has no Continuous linetype for the layer",
                "give --ltype NAME, one of the drawing's linetypes",
            )
        })?,
    };
    let lw = args
        .get("--lineweight")
        .map(|v| lineweight_arg(sp, v))
        .transpose()?
        .unwrap_or(-3);
    let s = cx.s;
    let (t, th) = table(cx)?;
    // the drawing's defaults: layer 0's plot style and material, else the first record's
    let model = t
        .entries
        .iter()
        .find(|u| first(s, u, 2).is_some_and(|p| s.text(p) == "0"))
        .or_else(|| t.entries.first());
    let pointer = |c: i32| {
        model
            .and_then(|u| first(s, u, c))
            .map(|p| s.tok.value(p).trim_ascii().to_vec())
    };
    let h = cx.hmax + 1;
    let mut pairs: Vec<(i32, Vec<u8>)> = vec![
        (0, b"LAYER".to_vec()),
        (5, cx.hex(h).into_bytes()),
        (330, cx.hex(th).into_bytes()),
        (100, b"AcDbSymbolTableRecord".to_vec()),
        (100, b"AcDbLayerTableRecord".to_vec()),
        (2, enc),
        (70, cx.int(0)),
        (62, cx.int(color)),
        (6, ltype.clone().into_bytes()),
        (370, cx.int(lw)),
    ];
    for c in [390, 347] {
        if let Some(v) = pointer(c) {
            pairs.push((c, v));
        }
    }
    let at = t.entries.last().map_or(t.head.end, |e| e.end);
    w.insert_before(at, &pairs);
    if let Some(p) = first(s, &t.head, 70) {
        w.set_value(p, &int_like(s.tok.value(p), t.entries.len() as i64 + 1));
        it.units.insert(unit_key(UnitKey::TableHead("LAYER")));
    }
    it.entries_created.insert(("LAYER".to_owned(), h));
    it.wants.push(Want::LayerEntry {
        h,
        name: name.clone(),
        color: Some(color),
        frozen: Some(false),
        locked: Some(false),
        ltype: Some(ltype),
        lw: Some(lw.to_string()),
    });
    raise_seed(cx, w, it, out, h);
    out.layers.push(("added", h, None));
    out.word = "added";
    out.stdout = format!("added layer {name} ({})", handle::key(h));
    out.viewing = Some(handle::key(h));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// layer set
// ---------------------------------------------------------------------------------------------

const LAYER_SET: Spec = Spec {
    verb: "layer set",
    valued: &["--color", "--ltype", "--lineweight"],
    bare: &["--on", "--off", "--freeze", "--thaw", "--lock", "--unlock"],
    words: true,
};

/// Which of a pair of switches was given: `Some(true)` the first, `Some(false)` the second.
fn switch(sp: &Spec, a: &args::Args, yes: &str, no: &str) -> Result<Option<bool>, CadError> {
    match (a.has(yes), a.has(no)) {
        (true, true) => Err(args::usage(sp, format!("{yes} and {no} together"))),
        (true, false) => Ok(Some(true)),
        (false, true) => Ok(Some(false)),
        (false, false) => Ok(None),
    }
}

/// `layer set NAME|@h:L [--color N] [--ltype NAME] [--lineweight N] [--on|--off]
/// [--freeze|--thaw] [--lock|--unlock]`: the layer's facts. A colour number drops a true
/// colour; on and off are the colour's sign.
pub(crate) fn layer_set(
    cx: &Cx<'_, '_>,
    w: &mut Writer<'_, '_>,
    it: &mut Intent,
    out: &mut Out,
    a: &[&str],
) -> Result<(), CadError> {
    let sp = &LAYER_SET;
    let args = sp.parse(a)?;
    let [which] = args.words.as_slice() else {
        return Err(args::usage(
            sp,
            "layer set takes one layer: its name or @h:HANDLE",
        ));
    };
    let on = switch(sp, &args, "--on", "--off")?;
    let freeze = switch(sp, &args, "--freeze", "--thaw")?;
    let lock = switch(sp, &args, "--lock", "--unlock")?;
    let color = args.get("--color").map(|v| color_arg(sp, v)).transpose()?;
    let ltype = args
        .get("--ltype")
        .map(|v| ltype_of(cx, sp, v))
        .transpose()?;
    let lw = args
        .get("--lineweight")
        .map(|v| lineweight_arg(sp, v))
        .transpose()?;
    if on.is_none()
        && freeze.is_none()
        && lock.is_none()
        && color.is_none()
        && ltype.is_none()
        && lw.is_none()
    {
        return Err(args::usage(
            sp,
            "layer set needs --color, --ltype, --lineweight, --on|--off, --freeze|--thaw or --lock|--unlock",
        ));
    }
    let s = cx.s;
    let i = layer_of(cx, which)?;
    let l = &cx.doc.layers[i];
    if l.xref {
        return Err(CadError::new(
            EXTERNAL_REFERENCE,
            format!("layer {:?} belongs to an external reference", l.name),
            "change it in the referenced drawing, then reload it in the app",
        ));
    }
    let h = l.handle.ok_or_else(|| {
        CadError::new(
            HANDLES_OFF,
            format!("layer {:?} has no handle", l.name),
            "save the drawing again in the app (it gives every object a handle)",
        )
    })?;
    if freeze == Some(true) && l.name.eq_ignore_ascii_case(&current(s)) {
        return Err(CadError::new(
            CURRENT_LAYER,
            format!("layer {:?} is the drawing's current layer", l.name),
            format!(
                "make another layer current in the app first, or turn it off: layer set {} --off",
                handle::key(h)
            ),
        ));
    }
    let (t, _) = table(cx)?;
    let u = &t.entries[i];
    let now = l.color.unwrap_or(7);
    let size = color.unwrap_or_else(|| if now == 0 { 7 } else { now.abs() });
    let lit = on.unwrap_or(now >= 0);
    let new_color = if lit { size } else { -size };
    if color.is_some() || on.is_some() {
        put(w, s, u, 62, new_color.to_string().as_bytes(), true);
    }
    if color.is_some() && !mutant::active("LayerTrueColourLeft") {
        drop_code(w, s, u, 420);
        drop_code(w, s, u, 430);
    }
    let flags = int_of(s, u, 70);
    let mut new_flags = flags;
    if let Some(f) = freeze {
        new_flags = if f { new_flags | 1 } else { new_flags & !1 };
    }
    if let Some(k) = lock {
        new_flags = if k { new_flags | 4 } else { new_flags & !4 };
    }
    if freeze.is_some() || lock.is_some() {
        put(w, s, u, 70, new_flags.to_string().as_bytes(), true);
    }
    if let Some(lt) = &ltype {
        put(w, s, u, 6, lt.as_bytes(), false);
    }
    if let Some(x) = lw {
        put(w, s, u, 370, x.to_string().as_bytes(), true);
    }
    it.entries.insert(h);
    it.wants.push(Want::LayerEntry {
        h,
        name: l.name.clone(),
        color: (color.is_some() || on.is_some()).then_some(new_color),
        frozen: freeze,
        locked: lock,
        ltype,
        lw: lw.map(|x| x.to_string()),
    });
    out.layers.push(("changed", h, None));
    out.word = "changed";
    out.stdout = format!("changed layer {} ({})", l.name, handle::key(h));
    out.viewing = Some(handle::key(h));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// layer rename
// ---------------------------------------------------------------------------------------------

const LAYER_RENAME: Spec = Spec {
    verb: "layer rename",
    valued: &[],
    bare: &[],
    words: true,
};

/// Whether pair `p` names the layer `old` (its value, trimmed, case-insensitive).
fn names(s: &Structure<'_>, p: usize, old: &str) -> bool {
    s.text(p).trim().eq_ignore_ascii_case(old)
}

/// A unit's layer references a rename writes: its own `8` (outside its groups and extension
/// data) and each `1003` of its extension data that names `old`; and the `8`s and `1003`s
/// elsewhere in it that name `old` too (inside a group), which it can't.
fn unit_refs(s: &Structure<'_>, u: &Unit, old: &str) -> (Vec<usize>, Vec<usize>) {
    let (mut ok, mut other) = (Vec::new(), Vec::new());
    let mut in102 = false;
    let mut xdata = false;
    let mut own8 = false;
    for p in u.first + 1..u.end {
        let c = s.tok.pairs[p].code;
        if codes::is_xdata(c) {
            xdata = true;
        }
        if c == 102 && !xdata {
            in102 = s.tok.value(p).trim_ascii().starts_with(b"{");
            continue;
        }
        let named = matches!(c, 8 | 1003) && names(s, p, old);
        if !named {
            if c == 8 && !in102 && !xdata {
                own8 = true;
            }
            continue;
        }
        if (c == 8 && !in102 && !xdata && !own8) || (c == 1003 && xdata) {
            if c == 8 {
                own8 = true;
            }
            ok.push(p);
        } else {
            other.push(p);
        }
    }
    (ok, other)
}

/// `layer rename OLD|@h:L NEW`: the layer's name, and with it every reference to it the pack
/// reads: each entity's layer (in model space, the layouts and every block definition, a
/// block reference's attributes and a polyline's vertices too), a block definition's own
/// layer, `$CLAYER`, and a `1003` (a layer name) in any entity's extension data. A reference
/// it can't write (in an object, a table entry, another application's object, the header
/// otherwise) refuses (`DXF-E032`), naming where it is.
pub(crate) fn layer_rename(
    cx: &Cx<'_, '_>,
    w: &mut Writer<'_, '_>,
    it: &mut Intent,
    out: &mut Out,
    a: &[&str],
) -> Result<(), CadError> {
    let sp = &LAYER_RENAME;
    let args = sp.parse(a)?;
    let [which, new] = args.words.as_slice() else {
        return Err(args::usage(
            sp,
            "layer rename takes the layer (its name or @h:HANDLE) and its new name",
        ));
    };
    let s = cx.s;
    let doc = cx.doc;
    let i = layer_of(cx, which)?;
    let l = &doc.layers[i];
    let protected = |n: &str| n == "0" || n.eq_ignore_ascii_case("DEFPOINTS");
    if protected(l.name.as_str()) || l.xref {
        return Err(CadError::new(
            NAME_PROTECTED,
            format!("layer {:?} keeps its name", l.name),
            if l.xref {
                "rename it in the referenced drawing, then reload it in the app"
            } else {
                "layers 0 and Defpoints are the format's own: rename another layer"
            },
        ));
    }
    let h = l.handle.ok_or_else(|| {
        CadError::new(
            HANDLES_OFF,
            format!("layer {:?} has no handle", l.name),
            "save the drawing again in the app (it gives every object a handle)",
        )
    })?;
    let enc = layer_name(cx, new)?;
    if protected(new.as_str()) {
        return Err(CadError::new(
            NAME_PROTECTED,
            format!("{new:?} is the format's own layer name"),
            "give another name",
        ));
    }
    if let Some((_, o)) = doc
        .layers
        .iter()
        .enumerate()
        .find(|(j, x)| *j != i && x.name.eq_ignore_ascii_case(new))
    {
        return Err(CadError::new(
            NAME_TAKEN,
            format!("layer {:?} has that name", o.name),
            "`layer list` lists the drawing's layers; give a name none has",
        ));
    }
    let old = l.name.clone();
    out.word = "renamed";
    out.viewing = Some(handle::key(h));
    if old == *new {
        out.stdout = format!("layer {old} is already named so");
        return Ok(());
    }
    let unknown = |what: String| {
        CadError::new(
            NAME_REF_UNKNOWN,
            format!("{what} names layer {old:?}, which the pack can't write"),
            "rename the layer in the app",
        )
    };
    // the pairs a rename writes, and the pairs it has looked at
    let mut writes: Vec<usize> = Vec::new();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    // the record's own name
    let (t, _) = table(cx)?;
    let rec = &t.entries[i];
    let name_at = first(s, rec, 2).ok_or_else(|| {
        CadError::new(
            LAYER_MISSING,
            format!("layer @h:{h:X} has no name"),
            "save the drawing again in the app",
        )
    })?;
    writes.push(name_at);
    seen.extend(rec.first..rec.end);
    // entities, wherever they are, with their followers
    let skip_blocks = mutant::active("LayerRefMissedInBlocks");
    for (e, eu) in s.entities.iter().enumerate() {
        let units = std::iter::once(&eu.head).chain(&eu.followers);
        let in_block = matches!(eu.place, crate::structure::Place::Block(_));
        let mut hit = false;
        for u in units {
            seen.extend(u.first..u.end);
            let (ok, other) = unit_refs(s, u, &old);
            if !other.is_empty() {
                return Err(unknown(doc.entity_address(e)));
            }
            if ok.is_empty() || (skip_blocks && in_block) {
                continue;
            }
            hit = true;
            writes.extend(ok);
        }
        if !hit {
            continue;
        }
        if doc.entities[e].edit == "proxy" {
            return Err(unknown(format!(
                "{} (another application's object)",
                doc.entity_address(e)
            )));
        }
        let eh = doc.entities[e].handle.ok_or_else(|| {
            CadError::new(
                HANDLES_OFF,
                format!("{} has no handle", doc.entity_address(e)),
                "save the drawing again in the app (it gives every object a handle)",
            )
        })?;
        it.renamed.insert(eh);
        if doc.entities[e].layer.eq_ignore_ascii_case(&old) {
            it.wants.push(Want::Layer {
                h: eh,
                name: new.clone(),
            });
        }
    }
    // block definitions' own units
    for b in &s.blocks {
        let id = unit_id(s, &b.head);
        for (u, key) in [
            (Some(&b.head), unit_key(UnitKey::Block(&id))),
            (b.endblk.as_ref(), unit_key(UnitKey::EndBlk(&id))),
        ] {
            let Some(u) = u else { continue };
            seen.extend(u.first..u.end);
            let (ok, other) = unit_refs(s, u, &old);
            if !other.is_empty() {
                return Err(unknown(format!("block definition {id}")));
            }
            if !ok.is_empty() && !skip_blocks {
                writes.extend(ok);
                it.units.insert(key);
            }
        }
    }
    // the header: $CLAYER is written; any other variable naming it isn't the pack's
    for v in &s.header {
        seen.extend(v.first..v.end);
        let named: Vec<usize> = (v.first + 1..v.end)
            .filter(|&p| matches!(s.tok.pairs[p].code, 8 | 1003) && names(s, p, &old))
            .collect();
        if named.is_empty() {
            continue;
        }
        if v.name.eq_ignore_ascii_case("$CLAYER") {
            writes.extend(named);
            it.header.insert("$CLAYER".into());
        } else {
            return Err(unknown(format!("header variable {}", v.name)));
        }
    }
    // anywhere else: a layer reference by code, or any text naming it in an object
    let objects: Vec<(usize, usize)> = s
        .sections
        .iter()
        .filter(|x| x.name == "OBJECTS")
        .map(|x| (x.first, x.end))
        .collect();
    let in_objects = |p: usize| objects.iter().any(|&(a, b)| (a..b).contains(&p));
    for p in 0..s.tok.pairs.len() {
        if seen.contains(&p) {
            continue;
        }
        let c = s.tok.pairs[p].code;
        let text = codes::ty(c) == codes::Ty::Str && !matches!(c, 0 | 100 | 102);
        let looks = matches!(c, 8 | 1003) || (in_objects(p) && text);
        if looks && names(s, p, &old) {
            let at = s.tok.pairs[p].start();
            return Err(unknown(format!("the pair at byte {at}")));
        }
    }
    for &p in &writes {
        let old_v = s.tok.value(p);
        let lead = old_v.iter().take_while(|b| **b == b' ').count();
        let trail = old_v.iter().rev().take_while(|b| **b == b' ').count();
        let mut v = if lead == old_v.len() {
            Vec::new()
        } else {
            old_v[..lead].to_vec()
        };
        v.extend_from_slice(&enc);
        if lead < old_v.len() {
            v.extend_from_slice(&old_v[old_v.len() - trail..]);
        }
        w.set_value(p, &v);
    }
    it.entries.insert(h);
    it.wants.push(Want::LayerEntry {
        h,
        name: new.clone(),
        color: None,
        frozen: None,
        locked: None,
        ltype: None,
        lw: None,
    });
    if !old.eq_ignore_ascii_case(new) {
        it.wants.push(Want::NameGone { old: old.clone() });
    }
    out.layers.push(("renamed", h, Some(old.clone())));
    out.stdout = format!(
        "renamed layer {old} to {new} ({}; {} references)",
        handle::key(h),
        writes.len()
    );
    Ok(())
}

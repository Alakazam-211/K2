//! Fields, the field list, dictionary variables, groups, multileader and multiline styles,
//! image definition reactors, raster variables, annotative context data and the kinds kept
//! whole by name, over hand-made bytes: one object at a time, its bit fields packed in the
//! row from our own reading of the specification, in the 2004 and the 2018 layouts.

mod support;

use std::f64::consts::FRAC_PI_2;

use dwg_format::bits::Colour;
use dwg_format::classes::Class;
use dwg_format::field::{field, field_list, ValueData};
use dwg_format::frame::{open, Ver};
use dwg_format::object::{object, Object};
use dwg_format::raw::context_data;
use dwg_format::styles::{
    dictionary_var, group, imagedef_reactor, mleader_style, mline_style, raster_variables,
};
use support::object::{b, bd, bd3, bl, bs, h, object as packed, rc, tu, tv, Parts, F};

/// The object common data: no reactors, no extension dictionary.
fn common(v: Ver) -> F {
    let mut f = [bl(0), b(true)].concat();
    if v >= Ver::R2013 {
        f.extend(b(false));
    }
    f
}

/// A text field: inline before 2007, else in the string stream.
fn text(v: Ver, s: &str, data: &mut F, strings: &mut F) {
    if v >= Ver::R2010 {
        strings.extend(tu(s));
    } else {
        data.extend(tv(s.as_bytes()));
    }
}

/// An object colour (`CMC`): by layer, no names.
fn cmc() -> F {
    [bs(256), bl(0xC000_0000), rc(0)].concat()
}

fn by_layer() -> Colour {
    Colour {
        index: 256,
        rgb: None,
        book: false,
        transparency: None,
    }
}

fn open_one(v: Ver, p: &Parts) -> (Vec<u8>, u64) {
    packed(v, p)
}

#[test]
pub fn fields() {
    for v in [Ver::R2004, Ver::R2018] {
        let modern = v >= Ver::R2010;
        let mut p = Parts::new(0x1F8, 0x20);
        let (mut d, mut s) = (common(v), Vec::new());
        text(v, "AcVar", &mut d, &mut s);
        text(v, "%<\\AcVar Date>%", &mut d, &mut s);
        d.extend([bl(1), bl(1)].concat());
        if !modern {
            text(v, "%tc1", &mut d, &mut s);
        }
        d.extend([bl(1), bl(2), bl(3), bl(2), bl(0)].concat());
        text(v, "", &mut d, &mut s);
        // the value: a text up to 2007, a long from 2007 (a text there is kept whole:
        // field_tails)
        if modern {
            d.extend([bl(0), bl(1), bl(12)].concat());
        } else {
            d.extend(bl(4));
            text(v, "12", &mut d, &mut s);
        }
        if modern {
            d.extend(bl(0));
            text(v, "", &mut d, &mut s);
            text(v, "12", &mut d, &mut s);
        }
        text(v, "12", &mut d, &mut s);
        d.extend([bl(2), bl(1)].concat());
        text(v, "k", &mut d, &mut s);
        // the child value: a double
        if modern {
            d.extend(bl(0));
        }
        d.extend([bl(2), bd(0.5)].concat());
        if modern {
            d.extend(bl(0));
            text(v, "", &mut d, &mut s);
            text(v, "", &mut d, &mut s);
        }
        p.data = d;
        p.strings = s;
        p.handles = [h(4, 0x10), h(3, 0x21), h(5, 0x22)].concat();
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = field(&mut o)
            .map(|f| {
                (
                    f.evaluator,
                    f.code,
                    f.children,
                    f.objects,
                    f.format,
                    f.value.map(|x| x.data),
                    f.value_string,
                    f.value_string_length,
                    f.child_values
                        .into_iter()
                        .map(|(k, x)| (k, x.data))
                        .collect::<Vec<_>>(),
                    f.tail.is_none(),
                )
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((
                "AcVar".to_owned(),
                "%<\\AcVar Date>%".to_owned(),
                vec![Some(0x21)],
                vec![Some(0x22)],
                if modern {
                    String::new()
                } else {
                    "%tc1".to_owned()
                },
                Some(if modern {
                    ValueData::Long(12)
                } else {
                    ValueData::Text("12".into())
                }),
                "12".to_owned(),
                2,
                vec![("k".to_owned(), ValueData::Double(0.5))],
                true
            )),
            "{v:?}: its code, its children and objects, its value, its child values"
        );
    }
}

#[test]
pub fn field_tails() {
    // a value of a type the specification doesn't lay out (128, a buffer), or from 2007 a text
    // (4): the read stops right after its type, and everything from there is kept whole; never
    // earlier, never later
    for (v, ty) in [(Ver::R2004, 128), (Ver::R2018, 128), (Ver::R2018, 4)] {
        let modern = v >= Ver::R2010;
        let mut p = Parts::new(0x1F8, 0x20);
        let (mut d, mut s) = (common(v), Vec::new());
        text(v, "AcVar", &mut d, &mut s);
        text(v, "%<\\AcVar Date>%", &mut d, &mut s);
        d.extend([bl(0), bl(0)].concat());
        if !modern {
            text(v, "%tc1", &mut d, &mut s);
        }
        d.extend([bl(1), bl(2), bl(3), bl(2), bl(0)].concat());
        text(v, "", &mut d, &mut s);
        if modern {
            d.extend(bl(0));
        }
        d.extend(bl(ty));
        let after = [bl(7), b(true), bd(0.5)].concat();
        d.extend(after.clone());
        if modern {
            s.extend(tu("rest"));
        }
        p.data = d;
        p.strings = s;
        p.handles = h(4, 0x10);
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = field(&mut o)
            .map(|f| {
                let t = f.tail.unwrap_or_default();
                (f.value.is_none(), f.stopped_at, t.data.len, t.strings.len)
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((
                true,
                Some(ty),
                width(&after),
                if modern { width(&tu("rest")) } else { 0 }
            )),
            "{v:?} type {ty}: kept whole from right after the value's type"
        );
    }
}

#[test]
pub fn field_lists() {
    let v = Ver::R2018;
    let mut p = Parts::new(0x1F9, 0x30);
    p.data = [common(v), bl(2), b(false)].concat();
    p.handles = [h(4, 0x0C), h(5, 0x20), h(5, 0x21)].concat();
    let (buf, at) = open_one(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = field_list(&mut o)
        .map(|f| (f.flag, f.fields))
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok((false, vec![Some(0x20), Some(0x21)])),
        "its fields, by handle"
    );
}

#[test]
pub fn dictionary_vars() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x1FA, 0x40);
        let (mut d, mut s) = ([common(v), rc(0)].concat(), Vec::new());
        text(v, "1:1", &mut d, &mut s);
        p.data = d;
        p.strings = s;
        p.handles = h(4, 0x3F);
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = dictionary_var(&mut o)
            .map(|x| (x.int, x.text))
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((0, "1:1".to_owned())),
            "{v:?}: its integer and its text"
        );
    }
}

#[test]
pub fn groups() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x48, 0x7B);
        let (mut d, mut s) = (common(v), Vec::new());
        text(v, "G1", &mut d, &mut s);
        d.extend([bs(0), bs(1), bl(2)].concat());
        p.data = d;
        p.strings = s;
        p.handles = [h(4, 0x0D), h(5, 0x80), h(5, 0x81)].concat();
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = group(&mut o)
            .map(|g| (g.name, g.unnamed, g.selectable, g.entities))
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok(("G1".to_owned(), 0, 1, vec![Some(0x80), Some(0x81)])),
            "{v:?}: its name, its flags, its entities"
        );
    }
}

/// A multileader style's data and strings (2018, or 2004 with the new format's fields when
/// `new_format`).
fn mleader_style_parts(v: Ver, new_format: bool) -> Parts {
    let modern = v >= Ver::R2010;
    let mut p = Parts::new(0x1FB, 0x50);
    if !modern && new_format {
        // extension data: one application's, one item (a group opened)
        p.eed = [bs(2), h(5, 0x12), rc(2), rc(0), bs(0)].concat();
    }
    let (mut d, mut s) = (common(v), Vec::new());
    if modern {
        d.extend(bs(2));
    }
    d.extend([bs(2), bs(1), bs(0), bl(2), bd(0.0), bd(0.0), bs(1)].concat());
    d.extend(cmc());
    d.extend([bl(25), b(true), bd(2.0), b(true), bd(8.0)].concat());
    text(v, "Standard", &mut d, &mut s);
    d.extend(bd(0.18));
    text(v, "", &mut d, &mut s);
    d.extend([bs(1), bs(1)].concat());
    if modern || new_format {
        d.extend(bs(1));
    }
    d.extend(bs(0));
    d.extend(cmc());
    d.extend([bd(0.18), b(false)].concat());
    if modern || new_format {
        d.extend(b(false));
    }
    d.extend(bd(4.0));
    d.extend(cmc());
    d.extend([bd3([1.0; 3]), b(false), bd(0.0), b(false), bs(0)].concat());
    d.extend([bd(1.0), b(false), b(false), bd(0.125)].concat());
    if modern {
        d.extend([bs(0), bs(9), bs(9)].concat());
    }
    p.data = d;
    p.strings = s;
    p.handles = [h(4, 0x4F), h(5, 0x14), h(5, 0), h(5, 0x11), h(5, 0)].concat();
    p
}

#[test]
pub fn mleader_styles() {
    for (v, new_format) in [
        (Ver::R2018, true),
        (Ver::R2013, true),
        (Ver::R2004, false),
        (Ver::R2004, true),
    ] {
        let p = mleader_style_parts(v, new_format);
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = mleader_style(&mut o)
            .map(|m| {
                (
                    m.description,
                    m.line_type,
                    m.text_style,
                    m.text_angle_type,
                    m.text_height,
                    m.break_size,
                    m.attachments,
                    m.tail,
                )
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((
                "Standard".to_owned(),
                Some(0x14),
                Some(0x11),
                new_format.then_some(1),
                0.18,
                0.125,
                (v >= Ver::R2010).then_some([0, 9, 9]),
                None
            )),
            "{v:?} new format {new_format}: its fields and handles, the new format's when present"
        );
    }
}

/// Bits in a run of packed fields.
fn width(f: &F) -> usize {
    f.iter().map(|x| x.1 as usize).sum()
}

#[test]
pub fn mleader_style_tails() {
    // from 2013 a style may hold more after the specification's fields: here a bit and a short
    // in the data, a text in the strings, a handle; the read keeps them whole, by length
    for v in [Ver::R2013, Ver::R2018] {
        let mut p = mleader_style_parts(v, true);
        let extra = [b(true), bs(3)].concat();
        p.data.extend(extra.clone());
        p.strings.extend(tu("x"));
        p.handles.extend(h(5, 0x33));
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = mleader_style(&mut o)
            .map(|m| {
                let t = m.tail.unwrap_or_default();
                (
                    m.attachments,
                    t.data.len,
                    t.strings.len,
                    t.handles.len >= width(&h(5, 0x33)),
                )
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((Some([0, 9, 9]), width(&extra), width(&tu("x")), true)),
            "{v:?}: the specification's fields read, what follows them kept whole by length"
        );
    }
}

#[test]
pub fn mline_styles() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x49, 0x74);
        let (mut d, mut s) = (common(v), Vec::new());
        text(v, "STANDARD", &mut d, &mut s);
        text(v, "", &mut d, &mut s);
        d.extend(bs(0));
        d.extend(cmc());
        d.extend([bd(FRAC_PI_2), bd(FRAC_PI_2), rc(2)].concat());
        for off in [0.5, -0.5] {
            d.extend(bd(off));
            d.extend(cmc());
            if v < Ver::R2018 {
                d.extend(bs(0));
            }
        }
        p.data = d;
        p.strings = s;
        let mut hs = h(4, 0x17);
        if v >= Ver::R2018 {
            hs.extend([h(5, 0x15), h(5, 0x15)].concat());
        }
        p.handles = hs;
        let (buf, at) = open_one(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = mline_style(&mut o)
            .map(|m| {
                (
                    m.name,
                    m.lines
                        .iter()
                        .map(|l| (l.offset, l.colour, l.ltype_index, l.ltype))
                        .collect::<Vec<_>>(),
                )
            })
            .map_err(|e| e.summary());
        let modern = v >= Ver::R2018;
        let line = |off: f64| {
            (
                off,
                by_layer(),
                (!modern).then_some(0),
                modern.then_some(0x15),
            )
        };
        assert_eq!(
            got,
            Ok(("STANDARD".to_owned(), vec![line(0.5), line(-0.5)])),
            "{v:?}: its lines, each with its linetype (an index before 2018, a handle from 2018)"
        );
    }
}

#[test]
pub fn image_variables() {
    let v = Ver::R2018;
    let mut p = Parts::new(0x1FC, 0x5A);
    p.data = [common(v), bl(2), bs(1), bs(1), bs(5)].concat();
    p.handles = h(4, 0x0D);
    let (buf, at) = open_one(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = raster_variables(&mut o)
        .map(|r| (r.class_version, r.frame, r.quality, r.units))
        .map_err(|e| e.summary());
    assert_eq!(got, Ok((2, 1, 1, 5)), "the raster variables");
    let mut p = Parts::new(0x1FD, 0x6C);
    p.data = [common(v), bl(2)].concat();
    p.handles = h(4, 0x6B);
    let (buf, at) = open_one(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = imagedef_reactor(&mut o)
        .map(|r| r.class_version)
        .map_err(|e| e.summary());
    assert_eq!(got, Ok(2), "an image definition reactor's class version");
}

#[test]
pub fn context_datas() {
    let v = Ver::R2018;
    let mut p = Parts::new(0x1FE, 0x90);
    p.data = [common(v), bs(3), b(true), b(true), rc(0x5A)].concat();
    p.handles = [h(4, 0x8F), h(5, 0x33)].concat();
    let (buf, at) = open_one(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = context_data(&mut o)
        .map(|c| {
            (
                c.version,
                c.has_file,
                c.default,
                c.rest.data.len,
                c.rest.data.bytes,
                c.rest.handles.bytes.first().copied(),
            )
        })
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok((3, true, true, 8, vec![0x5A], Some(0x51))),
        "its common context data, then its kind's fields and handles kept whole"
    );
}

fn class(number: u16, name: &str) -> Class {
    Class {
        number,
        proxy_flags: 0,
        app_name: "ObjectDBX Classes".into(),
        cpp_name: format!("AcDb{name}"),
        dxf_name: name.into(),
        zombie: false,
        item_class_id: 0x1F3,
        instances: 1,
    }
}

#[test]
pub fn objects_kept_whole_or_placed() {
    let v = Ver::R2018;
    let cls = vec![
        class(500, "AEC_DISP_PROPS_WALL"),
        class(501, "ACDB_BLKREFOBJECTCONTEXTDATA_CLASS"),
        class(502, "ACDBPLACEHOLDER"),
        class(503, "WIPEOUTVARIABLES"),
    ];
    let parts = |ty: u16, data: F| {
        let mut p = Parts::new(ty, 0x100 + u64::from(ty));
        p.data = data;
        p.handles = h(4, 0x0C);
        p
    };
    let kinds: Vec<(String, &str)> = [
        parts(500, [common(v), rc(1)].concat()),
        parts(501, [common(v), bs(3), b(false), b(false)].concat()),
        parts(502, common(v)),
        parts(503, [common(v), rc(1)].concat()),
    ]
    .iter()
    .map(|p| {
        let (buf, at) = open_one(v, p);
        let r = object(&buf, at, v, &cls).expect("reads");
        let what = match r.object {
            Object::Raw(_) => "raw",
            Object::ContextData(_) => "context",
            Object::Placeholder(_) => "placeholder",
            Object::Head => "head",
            _ => "other",
        };
        (r.kind, what)
    })
    .collect();
    assert_eq!(
        kinds,
        vec![
            ("AEC_DISP_PROPS_WALL".to_owned(), "raw"),
            ("ACDB_BLKREFOBJECTCONTEXTDATA_CLASS".to_owned(), "context"),
            ("ACDBPLACEHOLDER".to_owned(), "placeholder"),
            ("WIPEOUTVARIABLES".to_owned(), "raw")
        ],
        "a vertical-application object and a kind without fields kept whole, context data, a placeholder"
    );
}

#[test]
pub fn table_geometries() {
    let v = Ver::R2018;
    let mut p = Parts::new(0x1FF, 0xA0);
    let mut d = [common(v), bl(1), bl(2), bl(2)].concat();
    for _ in 0..2 {
        d.extend([bl(0), bd(10.0), bd(4.0), bl(1)].concat());
        d.extend([bd3([0.5, -0.5, 0.0]), bd3([5.0, -2.0, 0.0])].concat());
        d.extend([bd(9.0), bd(3.0), bd(10.0), bd(4.0), bd(0.0)].concat());
    }
    p.data = d;
    p.handles = [h(4, 0x9F), h(5, 0), h(5, 0)].concat();
    let (buf, at) = open_one(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = dwg_format::styles::table_geometry(&mut o)
        .map(|t| {
            (
                t.rows,
                t.columns,
                t.cells.len(),
                t.cells
                    .iter()
                    .map(|c| (c.size_with_gap, c.contents.len()))
                    .collect::<Vec<_>>(),
            )
        })
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok((1, 2, 2, vec![([10.0, 4.0], 1), ([10.0, 4.0], 1)])),
        "its rows and columns, each cell's size and contents"
    );
}

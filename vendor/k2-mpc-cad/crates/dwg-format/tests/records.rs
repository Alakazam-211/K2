//! Dictionaries, extension records, annotation scales, page setups and the kinds kept whole,
//! over hand-made bytes: one object at a time, its bit fields packed in the row from our own
//! reading of the specification, in the 2004 and the 2018 layouts; then any object read by its
//! kind.

mod support;

use dwg_format::classes::Class;
use dwg_format::dictionary::{dictionary, value_type, xrecord, ValueType, XValue};
use dwg_format::frame::{open, Ver};
use dwg_format::object::{object, Object};
use dwg_format::raw::raw_object;
use dwg_format::settings::{page_setup, scale};
use support::bytes;
use support::object::{b, bd, bl, bs, h, object as packed, rc, tu, tv, Parts, F};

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

#[test]
pub fn dictionaries() {
    for v in [Ver::R2004, Ver::R2018] {
        for with_default in [false, true] {
            let mut p = Parts::new(0x2A, 0x0C);
            let (mut d, mut s) = ([common(v), bl(2), bs(1), rc(1)].concat(), Vec::new());
            text(v, "ACAD_GROUP", &mut d, &mut s);
            text(v, "ACAD_LAYOUT", &mut d, &mut s);
            p.data = d;
            p.strings = s;
            let mut hs = [h(4, 0), h(2, 0x0D), h(2, 0x1A)].concat();
            if with_default {
                hs.extend(h(5, 0x0D));
            }
            p.handles = hs;
            let (buf, at) = packed(v, &p);
            let mut o = open(&buf, at, v).expect("opens");
            let got = dictionary(&mut o, with_default)
                .map(|d| (d.cloning, d.hard_owner, d.entries, d.default))
                .map_err(|e| e.summary());
            assert_eq!(
                got,
                Ok((
                    1,
                    1,
                    vec![
                        ("ACAD_GROUP".to_owned(), Some(0x0D)),
                        ("ACAD_LAYOUT".to_owned(), Some(0x1A))
                    ],
                    with_default.then_some(0x0D)
                )),
                "{v:?} default {with_default}: its flags, its entries in order, its default"
            );
        }
    }
}

/// An extension record's item bytes: its group code, then its value as the row gives it.
fn item(code: i16, value: &[u8]) -> Vec<u8> {
    let mut out = code.to_le_bytes().to_vec();
    out.extend_from_slice(value);
    out
}

fn text_bytes(v: Ver, s: &str) -> Vec<u8> {
    if v >= Ver::R2010 {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = (units.len() as u16).to_le_bytes().to_vec();
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    } else {
        // its length as a short, its code page as a byte, then its bytes
        let mut out = (s.len() as u16).to_le_bytes().to_vec();
        out.push(30);
        out.extend_from_slice(s.as_bytes());
        out
    }
}

#[test]
pub fn xrecords() {
    for v in [Ver::R2004, Ver::R2018] {
        let point: Vec<u8> = [1.0f64, 2.0, 3.0]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        let handle_item = item(330, &0x1234u64.to_le_bytes());
        let items: Vec<u8> = [
            item(1, &text_bytes(v, "note")),
            item(10, &point),
            item(40, &0.5f64.to_le_bytes()),
            item(70, &(-2i16).to_le_bytes()),
            item(90, &7i32.to_le_bytes()),
            item(160, &(-9i64).to_le_bytes()),
            item(280, &[3]),
            item(290, &[1]),
            handle_item.clone(),
        ]
        .concat();
        let mut p = Parts::new(0x1F4, 0x28);
        p.data = [common(v), bl(items.len() as u32), bytes(&items), bs(1)].concat();
        p.handles = [h(4, 0x0C), h(3, 0x20), h(4, 0x21)].concat();
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = xrecord(&mut o)
            .map(|x| (x.cloning, x.items, x.tail.bytes, x.objects))
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((
                1,
                vec![
                    (1, XValue::Text("note".into())),
                    (10, XValue::Point([1.0, 2.0, 3.0])),
                    (40, XValue::Real(0.5)),
                    (70, XValue::I16(-2)),
                    (90, XValue::I32(7)),
                    (160, XValue::I64(-9)),
                    (280, XValue::I8(3)),
                    (290, XValue::I8(1)),
                ],
                handle_item,
                vec![Some(0x20), Some(0x21)]
            )),
            "{v:?}: its items by group code, the handle item on kept whole, its objects"
        );
    }
}

#[test]
pub fn xrecord_value_types() {
    let want = [
        (1, Some(ValueType::Text)),
        (5, None),
        (10, Some(ValueType::Point)),
        (40, Some(ValueType::Real)),
        (70, Some(ValueType::I16)),
        (90, Some(ValueType::I32)),
        (160, Some(ValueType::I64)),
        (280, Some(ValueType::I8)),
        (290, Some(ValueType::I8)),
        (310, None),
        (330, None),
        (1000, Some(ValueType::Text)),
        (1004, None),
        (1010, Some(ValueType::Point)),
        (1071, Some(ValueType::I32)),
        (-1, None),
    ];
    for (code, t) in want {
        assert_eq!(value_type(code), t, "group code {code}");
    }
}

#[test]
pub fn scales() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x1F5, 0x50);
        let (mut d, mut s) = ([common(v), bs(0)].concat(), Vec::new());
        text(v, "1:2", &mut d, &mut s);
        d.extend([bd(1.0), bd(2.0), b(false)].concat());
        p.data = d;
        p.strings = s;
        p.handles = h(4, 0x4F);
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = scale(&mut o)
            .map(|x| (x.flag, x.name, x.paper, x.drawing, x.unit))
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((0, "1:2".to_owned(), 1.0, 2.0, false)),
            "{v:?}: its name, paper units over drawing units"
        );
    }
}

#[test]
pub fn page_setups() {
    let v = Ver::R2018;
    let mut p = Parts::new(0x1F6, 0x60);
    let mut d = common(v);
    d.extend(bs(0));
    d.extend([bd(5.0), bd(6.0), bd(7.0), bd(8.0), bd(297.0), bd(210.0)].concat());
    d.extend([bd(0.0), bd(0.0), bs(1), bs(1), bs(0)].concat());
    d.extend([bd(0.0), bd(0.0), bd(0.0), bd(0.0), bd(1.0), bd(1.0)].concat());
    d.extend([bs(0), bd(1.0), bd(0.0), bd(0.0)].concat());
    d.extend([bs(2), bs(3), bs(300)].concat());
    p.data = d;
    p.strings = [tu("Setup 1"), tu("plotter"), tu("A4"), tu("")].concat();
    p.handles = [h(4, 0x5F), h(5, 0x33)].concat();
    let (buf, at) = packed(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = page_setup(&mut o)
        .map(|x| {
            let s = x.settings;
            (
                s.name,
                s.printer,
                s.paper_size,
                s.margins,
                s.paper,
                s.rotation,
                s.shade,
                x.handles.bytes.first().copied(),
            )
        })
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok((
            "Setup 1".to_owned(),
            "plotter".to_owned(),
            "A4".to_owned(),
            [5.0, 6.0, 7.0, 8.0],
            [297.0, 210.0],
            1,
            [2, 3, 300],
            Some(0x51)
        )),
        "its plot settings, and its handles after the common ones kept whole"
    );
}

#[test]
pub fn raw_objects() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x1F7, 0x70);
        p.data = [common(v), rc(0xAB), b(true)].concat();
        if v >= Ver::R2010 {
            p.strings = tu("x");
        }
        p.handles = [h(4, 0x6F), h(3, 0x40)].concat();
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = raw_object(&mut o)
            .map(|r| {
                (
                    r.data.len,
                    r.data.bytes,
                    r.strings.len,
                    r.handles.bytes.get(..2).map(<[u8]>::to_vec),
                )
            })
            .map_err(|e| e.summary());
        // the string stream: `tu("x")`, a coded length of 10 bits and one character
        let strings = if v >= Ver::R2010 { 26 } else { 0 };
        assert_eq!(
            got,
            Ok((9, vec![0xAB, 0x80], strings, Some(vec![0x31, 0x40]))),
            "{v:?}: its data, its strings and its handles after the common ones, kept whole"
        );
    }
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
pub fn objects_read_by_kind() {
    let v = Ver::R2018;
    let cls = vec![
        class(500, "SCALE"),
        class(501, "VISUALSTYLE"),
        class(502, "UNNAMED_KIND"),
    ];
    let mut scale_obj = Parts::new(500, 0x50);
    scale_obj.data = [common(v), bs(0), bd(1.0), bd(1.0), b(true)].concat();
    scale_obj.strings = tu("1:1");
    scale_obj.handles = h(4, 0x4F);
    let mut style = Parts::new(501, 0x51);
    style.data = [common(v), rc(7)].concat();
    style.handles = h(4, 0x4F);
    let mut other = Parts::new(502, 0x52);
    other.data = [common(v), rc(7)].concat();
    other.handles = h(4, 0x4F);
    let kinds: Vec<(String, &str)> = [scale_obj, style, other]
        .iter()
        .map(|p| {
            let (buf, at) = packed(v, p);
            let r = object(&buf, at, v, &cls).expect("reads");
            let what = match r.object {
                Object::Scale(_) => "decoded",
                Object::Raw(_) => "raw",
                Object::Head => "head",
                _ => "other",
            };
            (r.kind, what)
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("SCALE".to_owned(), "decoded"),
            ("VISUALSTYLE".to_owned(), "raw"),
            ("UNNAMED_KIND".to_owned(), "head")
        ],
        "each kind read as its kind: with its fields, kept whole, by its head"
    );
}

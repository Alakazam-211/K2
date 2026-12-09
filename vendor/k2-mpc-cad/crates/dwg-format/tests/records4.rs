//! The dynamic-block kinds and the evaluation graph, kept whole, and the bound on an object's
//! reactor count, over hand-made bytes: one object at a time, read by its kind through a class
//! list, in the 2004 and the 2018 layouts.

mod support;

use dwg_format::classes::Class;
use dwg_format::frame::{open, Ver};
use dwg_format::object::{object, Object};
use support::object::{b, bl, bs, h, object as packed, rc, tu, tv, Parts, F};

/// The object common data: no reactors, no extension dictionary.
fn common(v: Ver) -> F {
    let mut f = [bl(0), b(true)].concat();
    if v >= Ver::R2013 {
        f.extend(b(false));
    }
    f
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

/// Bits in a run of packed fields.
fn width(f: &F) -> usize {
    f.iter().map(|x| x.1 as usize).sum()
}

/// An object of class number `ty`: its common data, then `data`, a text (inline before 2007,
/// else in the string stream), and its owner and one more handle.
fn parts(v: Ver, ty: u16, data: &F) -> Parts {
    let mut p = Parts::new(ty, 0x200 + u64::from(ty));
    p.data = [common(v), data.clone()].concat();
    if v >= Ver::R2010 {
        p.strings = tu("x");
    } else {
        p.data.extend(tv(b"x"));
    }
    p.handles = [h(4, 0x0D), h(5, 0x44)].concat();
    p
}

/// What a read of `p` gives: the kind's name, then `raw` with the data and string bits kept
/// and whether the handles kept hold the one after the owner, or `head`.
fn read(v: Ver, p: &Parts, cls: &[Class]) -> (String, String) {
    let (buf, at) = packed(v, p);
    let r = object(&buf, at, v, cls).expect("reads");
    let what = match &r.object {
        Object::Raw(x) => format!(
            "raw data {} strings {} handles {}",
            x.data.len,
            x.strings.len,
            x.handles.len >= width(&h(5, 0x44))
        ),
        Object::Head => "head".to_owned(),
        _ => "other".to_owned(),
    };
    (r.kind, what)
}

/// What a kept-whole object of `parts(v, _, data)` holds.
fn kept(v: Ver, data: &F) -> String {
    let (d, s) = if v >= Ver::R2010 {
        (width(data), width(&tu("x")))
    } else {
        (width(data) + width(&tv(b"x")), 0)
    };
    format!("raw data {d} strings {s} handles true")
}

#[test]
pub fn dynamic_block_kinds_kept_whole() {
    // three kinds of the list kept whole with their three lengths; a kind the list doesn't name
    // stays head-only, whatever its name begins with
    for v in [Ver::R2004, Ver::R2018] {
        let cls = vec![
            class(500, "BLOCKLINEARGRIP"),
            class(501, "BLOCKMOVEACTION"),
            class(502, "ACDB_BLOCKREPRESENTATION_DATA"),
            class(503, "BLOCKNOTONTHELIST"),
        ];
        let data = [bl(2), bs(7), rc(1), b(true)].concat();
        let got: Vec<(String, String)> = (500..504)
            .map(|ty| read(v, &parts(v, ty, &data), &cls))
            .collect();
        assert_eq!(
            got,
            vec![
                ("BLOCKLINEARGRIP".to_owned(), kept(v, &data)),
                ("BLOCKMOVEACTION".to_owned(), kept(v, &data)),
                ("ACDB_BLOCKREPRESENTATION_DATA".to_owned(), kept(v, &data)),
                ("BLOCKNOTONTHELIST".to_owned(), "head".to_owned())
            ],
            "{v:?}: the listed kinds kept whole, an unlisted one head-only"
        );
    }
}

#[test]
pub fn evaluation_graph_kept_whole() {
    for v in [Ver::R2004, Ver::R2018] {
        let cls = vec![class(500, "ACAD_EVALUATION_GRAPH")];
        let data = [bl(3), bl(0), bl(1), bs(2), b(false)].concat();
        let got = read(v, &parts(v, 500, &data), &cls);
        assert_eq!(
            got,
            ("ACAD_EVALUATION_GRAPH".to_owned(), kept(v, &data)),
            "{v:?}: the evaluation graph kept whole, its lists never read as fields"
        );
    }
}

#[test]
pub fn reactor_count_bounded() {
    // a reactor count the handle stream can't hold is refused before anything is read
    for v in [Ver::R2004, Ver::R2018] {
        let cls = vec![class(500, "ACAD_EVALUATION_GRAPH")];
        let mut p = Parts::new(500, 0x210);
        p.data = [bl(100), b(true)].concat();
        if v >= Ver::R2013 {
            p.data.extend(b(false));
        }
        p.handles = h(4, 0x0D);
        let (buf, at) = packed(v, &p);
        let got = open(&buf, at, v)
            .and_then(|_| object(&buf, at, v, &cls))
            .map(|_| ())
            .map_err(|e| (e.code.id, e.why));
        assert_eq!(
            got,
            Err((
                "DWG-E003",
                "more reactors than the handle stream holds".to_owned()
            )),
            "{v:?}: the reactor count refused against the handle stream"
        );
    }
}

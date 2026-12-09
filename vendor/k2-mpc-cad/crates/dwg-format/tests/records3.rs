//! Named views, named coordinate systems, viewport table entries, spatial filters, table
//! styles, cell style maps and table contents, over hand-made bytes: one object at a time, its
//! bit fields packed in the row from our own reading of the specification, in the 2004 and the
//! 2018 layouts.

mod support;

use dwg_format::cells::{cell_style_map, table_content, table_style, Content};
use dwg_format::field::ValueData;
use dwg_format::frame::{open, Ver};
use dwg_format::styles::spatial_filter;
use dwg_format::tables::{ucs, view, vport};
use support::object::{b, bd, bd3, bl, bs, h, object as packed, rc, rd, tu, tv, Parts, F};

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

/// A table entry's name and flags: from 2007 one short after the name (in the string stream);
/// before, the 64-flag, the external reference index plus one, the dependent flag.
fn entry(v: Ver, name: &str, data: &mut F, strings: &mut F) {
    text(v, name, data, strings);
    if v >= Ver::R2010 {
        data.extend(bs(0));
    } else {
        data.extend([b(false), bs(0), b(false)].concat());
    }
}

/// An object colour (`CMC`): by layer, no names.
fn cmc() -> F {
    [bs(256), bl(0xC000_0000), rc(0)].concat()
}

fn rd2(x: f64, y: f64) -> F {
    [rd(x), rd(y)].concat()
}

/// Bits in a run of packed fields.
fn width(f: &F) -> usize {
    f.iter().map(|x| x.1 as usize).sum()
}

/// What a view and a viewport share: height 10, width (or aspect) 20, center, target,
/// direction, twist, lens, clips, the 4 mode bits (0b1011), render mode 2, and from 2007 the
/// lighting.
fn view_fields(v: Ver) -> F {
    let mut f = [
        bd(10.0),
        bd(20.0),
        rd2(1.0, 2.0),
        bd3([0.0; 3]),
        bd3([0.0, 0.0, 1.0]),
        bd(0.0),
        bd(50.0),
        bd(0.0),
        bd(0.0),
        vec![(0b1011, 4)],
        rc(2),
    ]
    .concat();
    if v >= Ver::R2010 {
        f.extend([b(true), rc(1), bd(0.0), bd(0.0), cmc()].concat());
    }
    f
}

fn view_parts(v: Ver, own_ucs: bool) -> Parts {
    let mut p = Parts::new(0x3D, 0x60);
    let (mut d, mut s) = (common(v), Vec::new());
    entry(v, "Front", &mut d, &mut s);
    d.extend(view_fields(v));
    d.extend([b(false), b(own_ucs)].concat());
    if own_ucs {
        d.extend([bd3([1.0, 2.0, 3.0]), bd3([1.0, 0.0, 0.0])].concat());
        d.extend([bd3([0.0, 1.0, 0.0]), bd(4.0), bs(0)].concat());
    }
    if v >= Ver::R2010 {
        d.extend(b(true));
    }
    p.data = d;
    p.strings = s;
    // owner, external reference block; from 2007 background, visual style, sun; base and named
    // coordinate systems; from 2007 the live section
    let mut hs = [h(4, 0x06), h(5, 0)].concat();
    if v >= Ver::R2010 {
        hs.extend([h(5, 0), h(5, 0x30), h(5, 0)].concat());
    }
    hs.extend([h(5, 0), h(5, 0x31)].concat());
    if v >= Ver::R2010 {
        hs.extend(h(5, 0));
    }
    p.handles = hs;
    p
}

#[test]
pub fn views() {
    for v in [Ver::R2004, Ver::R2018] {
        for own_ucs in [false, true] {
            let p = view_parts(v, own_ucs);
            let (buf, at) = packed(v, &p);
            let mut o = open(&buf, at, v).expect("opens");
            let got = view(&mut o)
                .map(|r| {
                    (
                        r.entry.name,
                        r.view.height,
                        r.view.width,
                        r.view.mode,
                        r.view.render_mode,
                        r.ucs.map(|u| u.origin),
                        r.camera_plottable,
                        r.named_ucs,
                    )
                })
                .map_err(|e| e.summary());
            assert_eq!(
                got,
                Ok((
                    "Front".to_owned(),
                    10.0,
                    20.0,
                    0b1011,
                    2,
                    own_ucs.then_some([1.0, 2.0, 3.0]),
                    v >= Ver::R2010,
                    Some(0x31)
                )),
                "{v:?} own coordinate system {own_ucs}: its fields, its handles"
            );
        }
    }
}

#[test]
pub fn coordinate_systems() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x3F, 0x61);
        let (mut d, mut s) = (common(v), Vec::new());
        entry(v, "Plan", &mut d, &mut s);
        d.extend([bd3([5.0, 6.0, 0.0]), bd3([1.0, 0.0, 0.0])].concat());
        d.extend([bd3([0.0, 1.0, 0.0]), bd(2.5), bs(1), bs(3)].concat());
        p.data = d;
        p.strings = s;
        p.handles = [h(4, 0x07), h(5, 0), h(5, 0x32), h(5, 0)].concat();
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = ucs(&mut o)
            .map(|u| {
                (
                    u.entry.name,
                    u.axes.origin,
                    u.axes.elevation,
                    u.axes.ortho_view_type,
                    u.ortho_type,
                    u.base_ucs,
                )
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok(("Plan".to_owned(), [5.0, 6.0, 0.0], 2.5, 1, 3, Some(0x32))),
            "{v:?}: its origin, axes, elevation, both orthographic types, its base"
        );
    }
}

#[test]
pub fn viewport_entries() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x41, 0x62);
        let (mut d, mut s) = (common(v), Vec::new());
        entry(v, "*Active", &mut d, &mut s);
        d.extend(view_fields(v));
        d.extend([rd2(0.0, 0.0), rd2(1.0, 1.0), b(false), bs(1000), b(true)].concat());
        // the UCS icon's two bits (0b11), grid on, its spacing, snap off, its style, isopair,
        // rotation, base, spacing
        d.extend([vec![(0b11, 2)], b(true), rd2(0.5, 0.5), b(false), b(false)].concat());
        d.extend([bs(0), bd(0.0), rd2(0.0, 0.0), rd2(0.5, 0.5)].concat());
        // the unnamed bit, coordinate system per viewport, its origin and axes, elevation, type
        d.extend([b(false), b(true), bd3([0.0; 3]), bd3([1.0, 0.0, 0.0])].concat());
        d.extend([bd3([0.0, 1.0, 0.0]), bd(0.0), bs(0)].concat());
        if v >= Ver::R2010 {
            d.extend([bs(7), bs(5)].concat());
        }
        p.data = d;
        p.strings = s;
        let mut hs = [h(4, 0x08), h(5, 0)].concat();
        if v >= Ver::R2010 {
            hs.extend([h(5, 0), h(5, 0x30), h(5, 0)].concat());
        }
        hs.extend([h(5, 0x33), h(5, 0)].concat());
        p.handles = hs;
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = vport(&mut o)
            .map(|r| {
                (
                    r.entry.name,
                    r.view.mode,
                    r.circle_zoom,
                    r.ucs_icon,
                    r.grid_spacing,
                    r.ucs_per_viewport,
                    r.grid,
                    r.named_ucs,
                )
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((
                "*Active".to_owned(),
                0b1011,
                1000,
                0b11,
                [0.5, 0.5],
                true,
                (v >= Ver::R2010).then_some((7, 5)),
                Some(0x33)
            )),
            "{v:?}: its view, its zoom, icon, grid and snap, its coordinate system"
        );
    }
}

#[test]
pub fn spatial_filters() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x1F4, 0x63);
        let mut d = common(v);
        d.extend([bs(2), rd2(0.0, 0.0), rd2(4.0, 3.0)].concat());
        d.extend([bd3([0.0, 0.0, 1.0]), bd3([1.0, 1.0, 0.0]), bs(1)].concat());
        // the front clip off (no distance), the back clip on at 2.5
        d.extend([bs(0), bs(1), bd(2.5)].concat());
        for _ in 0..24 {
            d.extend(bd(1.0));
        }
        p.data = d;
        p.handles = h(4, 0x09);
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = spatial_filter(&mut o)
            .map(|f| (f.points, f.front_clip, f.back_clip, f.clip_bound[11]))
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok((vec![[0.0, 0.0], [4.0, 3.0]], None, Some(2.5), 1.0)),
            "{v:?}: its boundary, a distance only for the clip that is on, its matrices"
        );
    }
}

/// A content format: its overrides, flags, data and unit types, format, rotation, block scale,
/// alignment 5, colour, text style, text height 0.25.
fn content_format(v: Ver, d: &mut F, s: &mut F, hs: &mut F) {
    d.extend([bl(0), bl(0), bl(512), bl(0)].concat());
    text(v, "", d, s);
    d.extend([bd(0.0), bd(1.0), bl(5), cmc()].concat());
    hs.extend(h(5, 0x11));
    d.extend(bd(0.25));
}

/// A cell style with data: no margin overrides, one border with its line.
fn cell_style(v: Ver, kind: u32, d: &mut F, s: &mut F, hs: &mut F) {
    d.extend([bl(kind), bs(1), bl(0), bl(0), cmc(), bl(1)].concat());
    content_format(v, d, s, hs);
    d.extend([bs(0), bl(1), bl(1), bl(0), bl(1), cmc(), bl(25)].concat());
    hs.extend(h(5, 0x15));
    d.extend([bl(0), bd(0.0)].concat());
}

#[test]
pub fn table_styles() {
    // before 2010: its settings and three row styles of six borders each
    let v = Ver::R2004;
    let mut p = Parts::new(0x1F5, 0x64);
    let (mut d, mut s) = (common(v), Vec::new());
    text(v, "Standard", &mut d, &mut s);
    d.extend([bs(0), bs(0), bd(0.06), bd(0.06), b(false), b(true)].concat());
    let mut hs = h(4, 0x0A);
    for _ in 0..3 {
        hs.extend(h(5, 0x11));
        d.extend([bd(0.18), bs(5), cmc(), cmc(), b(false)].concat());
        for _ in 0..6 {
            d.extend([bs(0), b(true), cmc()].concat());
        }
    }
    p.data = d;
    p.strings = s;
    p.handles = hs;
    let (buf, at) = packed(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = table_style(&mut o)
        .map(|t| {
            (
                t.description,
                t.suppress_header,
                t.rows.len(),
                t.rows.iter().map(|r| r.borders.len()).sum::<usize>(),
                t.rows[2].text_style,
                t.tail.is_none(),
            )
        })
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok(("Standard".to_owned(), true, 3, 18, Some(0x11), true)),
        "2004: its description, its flags, three row styles of six borders"
    );

    // from 2010: the unnamed byte, the description, two unnamed longs and a handle, the table
    // cell style, its id, class and name, then the count of the other styles; what follows the
    // count is kept whole
    let v = Ver::R2018;
    let mut p = Parts::new(0x1F5, 0x64);
    let (mut d, mut s, mut hs) = (common(v), Vec::new(), h(4, 0x0A));
    d.extend(rc(0));
    text(v, "Standard", &mut d, &mut s);
    d.extend([bl(0), bl(101)].concat());
    hs.extend(h(3, 0x40));
    cell_style(v, 5, &mut d, &mut s, &mut hs);
    d.extend([bl(4), bl(2)].concat());
    text(v, "Table", &mut d, &mut s);
    d.extend(bl(3));
    let after = [bl(1), b(true), b(false), bs(5)].concat();
    d.extend(after.clone());
    p.data = d;
    p.strings = s;
    p.handles = hs;
    let (buf, at) = packed(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = table_style(&mut o)
        .map(|t| {
            let table = t.table.expect("its table cell style");
            let tail = t.tail.unwrap_or_default();
            (
                t.description,
                t.owned,
                table.id,
                table.name,
                table.style.data.map(|x| x.content.text_height),
                t.style_count,
                tail.data.len,
            )
        })
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok((
            "Standard".to_owned(),
            Some(0x40),
            4,
            "Table".to_owned(),
            Some(0.25),
            3,
            width(&after)
        )),
        "2018: the table cell style read, the other styles kept whole from right after their count"
    );
}

#[test]
pub fn cell_style_maps() {
    for v in [Ver::R2004, Ver::R2018] {
        let mut p = Parts::new(0x1F6, 0x65);
        let (mut d, mut s, mut hs) = (common(v), Vec::new(), h(4, 0x0B));
        d.extend(bl(2));
        for (id, name) in [(1, "_TITLE"), (3, "_DATA")] {
            cell_style(v, 5, &mut d, &mut s, &mut hs);
            d.extend([bl(id), bl(1)].concat());
            text(v, name, &mut d, &mut s);
        }
        p.data = d;
        p.strings = s;
        p.handles = hs;
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = cell_style_map(&mut o)
            .map(|m| {
                m.styles
                    .into_iter()
                    .map(|n| {
                        let data = n.style.data.expect("data");
                        (
                            n.id,
                            n.name,
                            data.margins,
                            data.borders.len(),
                            data.borders[0].line.as_ref().map(|l| l.weight),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .map_err(|e| e.summary());
        assert_eq!(
            got,
            Ok(vec![
                (1, "_TITLE".to_owned(), None, 1, Some(25)),
                (3, "_DATA".to_owned(), None, 1, Some(25))
            ]),
            "{v:?}: each style's id, name, no margins, its border"
        );
    }
}

/// A cell style with no data (its type alone).
fn bare_style(kind: u32) -> F {
    [bl(kind), bs(0)].concat()
}

/// A table content of one column and one row of one cell holding a value of `ty` (a long 7, or
/// a text "A1"), then (when `rest`) the field references, the table's style, one merged range
/// and the table style.
fn table_content_parts(v: Ver, ty: u32, rest: &F) -> Parts {
    let modern = v >= Ver::R2010;
    let mut p = Parts::new(0x1F7, 0x66);
    let (mut d, mut s, mut hs) = (common(v), Vec::new(), h(4, 0x0C));
    text(v, "", &mut d, &mut s);
    text(v, "", &mut d, &mut s);
    d.extend(bl(1));
    text(v, "A", &mut d, &mut s);
    d.extend([bl(0), bl(0), bare_style(3), bl(0), bd(30.0)].concat());
    d.extend([bl(1), bl(1), bl(0)].concat());
    text(v, "", &mut d, &mut s);
    d.extend([bl(0), bl(0), bl(0), bl(1), bl(1)].concat());
    if modern {
        d.extend(bl(0));
    }
    d.extend(bl(ty));
    if ty == 4 {
        text(v, "A1", &mut d, &mut s);
    } else {
        d.extend(bl(7));
    }
    if modern {
        d.extend(bl(0));
        text(v, "", &mut d, &mut s);
        text(v, "", &mut d, &mut s);
    }
    d.extend([bl(0), bs(0), bare_style(1), bl(0), bl(0)].concat());
    d.extend([bl(0), bl(0), bare_style(2), bl(0), bd(8.0)].concat());
    d.extend(rest.clone());
    hs.extend(h(5, 0x50));
    p.data = d;
    p.strings = s;
    p.handles = hs;
    p
}

#[test]
pub fn table_contents() {
    // read to its end: no field references, the table's style, one merged range, the style
    let rest = [bl(0), bare_style(5), bl(1), bl(0), bl(0), bl(1), bl(2)].concat();
    for (v, ty) in [(Ver::R2004, 1), (Ver::R2018, 1), (Ver::R2004, 4)] {
        let p = table_content_parts(v, ty, &rest);
        let (buf, at) = packed(v, &p);
        let mut o = open(&buf, at, v).expect("opens");
        let got = table_content(&mut o)
            .map(|t| {
                let data = match &t.rows[0].cells[0].contents[0].content {
                    Content::Value(x) => Some(x.data.clone()),
                    _ => None,
                };
                (
                    t.columns.len(),
                    t.columns[0].width,
                    t.rows[0].height,
                    data,
                    t.merged,
                    t.table_style,
                    t.tail.is_none(),
                )
            })
            .map_err(|e| e.summary());
        let want = if ty == 4 {
            ValueData::Text("A1".into())
        } else {
            ValueData::Long(7)
        };
        assert_eq!(
            got,
            Ok((
                1,
                30.0,
                8.0,
                Some(want),
                vec![[0, 0, 1, 2]],
                Some(0x50),
                true
            )),
            "{v:?} value type {ty}: its column, its row and cell, its merged range, its style"
        );
    }
}

#[test]
pub fn table_content_text_values_kept_whole() {
    // from 2007 a text value stops the read right after its type: its column is read, its row
    // isn't, and everything from the value's data on is kept whole, never earlier
    let v = Ver::R2018;
    let rest = [bl(0), bare_style(5), bl(0)].concat();
    let p = table_content_parts(v, 4, &rest);
    // the data bits after the value's type: its unit type, the content's attribute count and
    // overrides flag, the cell's style and id and geometry flag, the row's custom data, style,
    // id and height, then the rest
    let after = [
        bl(0),
        bl(0),
        bs(0),
        bare_style(1),
        bl(0),
        bl(0),
        bl(0),
        bl(0),
        bare_style(2),
        bl(0),
        bd(8.0),
        rest,
    ]
    .concat();
    let (buf, at) = packed(v, &p);
    let mut o = open(&buf, at, v).expect("opens");
    let got = table_content(&mut o)
        .map(|t| {
            let tail = t.tail.unwrap_or_default();
            (
                t.columns.len(),
                t.rows.len(),
                t.stopped_at,
                tail.data.len,
                tail.strings.len,
            )
        })
        .map_err(|e| e.summary());
    assert_eq!(
        got,
        Ok((
            1,
            0,
            Some(4),
            width(&after),
            width(&[tu("A1"), tu(""), tu("")].concat())
        )),
        "2018: kept whole from right after the text value's type"
    );
}

//! Shifting a sheet with a drawing and a chart: the rows, shared by `tests/shift_drawings.rs`
//! and the planted faults in `tests/mutants.rs`. Each returns `Err("<row>: ...")`.
//!
//! The workbook: `Data` (sheetId 1), rows 1 to 12, with a drawing of three objects: a chart in
//! a two-cell anchor that moves and sizes with its cells (B7:F11), a shape that moves but keeps
//! its size (D3:E4, `editAs="oneCell"`), and a one-cell anchored shape at H2; and the chart's
//! series over `Data!$B$2:$B$6`, its categories over `Data!$A$2:$A$6`.

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::drawing::{self, Anchor, AnchorMode};
use k2_mpc_xlsx::verbs::{apply, version_of, Edit};
use k2_mpc_xlsx::{read, XlsxLimits};

use super::{inline, num, row, Book, SheetSpec, REL};

type Row = Result<(), String>;

const CT_DRAWING: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
const CT_CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const RNS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn corner(tag: &str, col: u32, row: u32) -> String {
    format!("<xdr:{tag}><xdr:col>{col}</xdr:col><xdr:colOff>9525</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>19050</xdr:rowOff></xdr:{tag}>")
}

fn shape(id: u32) -> String {
    format!("<xdr:sp macro=\"\" textlink=\"\"><xdr:nvSpPr><xdr:cNvPr id=\"{id}\" name=\"Shape {id}\"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp><xdr:clientData/>")
}

fn drawing_xml() -> String {
    let chart = format!(
        "<xdr:twoCellAnchor>{}{}<xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"2\" name=\"Chart 1\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{C}\"><c:chart xmlns:c=\"{C}\" r:id=\"rId1\"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>",
        corner("from", 1, 6),
        corner("to", 5, 10)
    );
    let keeps = format!(
        "<xdr:twoCellAnchor editAs=\"oneCell\">{}{}{}</xdr:twoCellAnchor>",
        corner("from", 3, 2),
        corner("to", 4, 3),
        shape(3)
    );
    let one = format!(
        "<xdr:oneCellAnchor>{}<xdr:ext cx=\"914400\" cy=\"914400\"/>{}</xdr:oneCellAnchor>",
        corner("from", 7, 1),
        shape(4)
    );
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<xdr:wsDr xmlns:xdr=\"{XDR}\" xmlns:a=\"{A}\" xmlns:r=\"{RNS}\">{chart}{keeps}{one}</xdr:wsDr>")
}

fn chart_xml() -> String {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<c:chartSpace xmlns:c=\"{C}\" xmlns:a=\"{A}\" xmlns:r=\"{RNS}\"><c:chart><c:plotArea><c:layout/><c:barChart><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/><c:ser><c:idx val=\"0\"/><c:order val=\"0\"/><c:cat><c:strRef><c:f>Data!$A$2:$A$6</c:f></c:strRef></c:cat><c:val><c:numRef><c:f>Data!$B$2:$B$6</c:f></c:numRef></c:val></c:ser><c:axId val=\"1\"/><c:axId val=\"2\"/></c:barChart><c:catAx><c:axId val=\"1\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"b\"/><c:crossAx val=\"2\"/></c:catAx><c:valAx><c:axId val=\"2\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"l\"/><c:crossAx val=\"1\"/></c:valAx></c:plotArea></c:chart></c:chartSpace>")
}

/// The workbook (see the module's notes).
pub fn book() -> Vec<u8> {
    let data: String = (1..=12u32)
        .map(|r| {
            row(
                r,
                &[
                    inline(&format!("A{r}"), &format!("item {r}")),
                    num(&format!("B{r}"), &(r * 10).to_string()),
                ],
            )
        })
        .collect();
    let mut s = SheetSpec::new("Data", 1, &data);
    s.after = "<drawing r:id=\"rIdD\"/>".into();
    let mut b = Book::new(vec![s]);
    let rel = |id: &str, ty: &str, target: &str| {
        format!("<Relationship Id=\"{id}\" Type=\"{REL}{ty}\" Target=\"{target}\"/>")
    };
    b.extra.push((
        "xl/worksheets/_rels/sheet1.xml.rels".into(),
        None,
        super::rels_xml(&rel("rIdD", "drawing", "../drawings/drawing1.xml")).into_bytes(),
    ));
    b.extra.push((
        "xl/drawings/drawing1.xml".into(),
        Some(CT_DRAWING.into()),
        drawing_xml().into_bytes(),
    ));
    b.extra.push((
        "xl/drawings/_rels/drawing1.xml.rels".into(),
        None,
        super::rels_xml(&rel("rId1", "chart", "../charts/chart1.xml")).into_bytes(),
    ));
    b.extra.push((
        "xl/charts/chart1.xml".into(),
        Some(CT_CHART.into()),
        chart_xml().into_bytes(),
    ));
    b.bytes()
}

fn l() -> XlsxLimits {
    XlsxLimits::default()
}

fn edit(bytes: &[u8], e: Edit) -> Result<Vec<u8>, String> {
    apply(bytes, &version_of(bytes), &e, &l()).map_err(|x| x.to_string())
}

fn ins(at: u32, n: u32) -> Edit {
    Edit::InsertRows {
        sheet: "Data".into(),
        at,
        n,
    }
}

fn del(at: u32, n: u32) -> Edit {
    Edit::DeleteRows {
        sheet: "Data".into(),
        at,
        n,
    }
}

fn part(bytes: &[u8], key: &str) -> String {
    let p = OpcPackage::open(bytes, &l().package).expect("a package");
    String::from_utf8(p.content(key).expect("the part").to_vec()).expect("utf-8")
}

fn anchors(bytes: &[u8]) -> Vec<Anchor> {
    let p = part(bytes, "xl/drawings/drawing1.xml");
    drawing::read("xl/drawings/drawing1.xml", p.as_bytes(), &l().package).anchors
}

fn a(mode: AnchorMode, from: &str, to: &str) -> Anchor {
    Anchor {
        mode,
        from: CellRef::parse(from).unwrap(),
        to: CellRef::parse(to).unwrap(),
    }
}

fn need(ok: bool, row: &str, what: impl FnOnce() -> String) -> Row {
    if ok {
        Ok(())
    } else {
        Err(format!("{row}: {}", what()))
    }
}

/// An insert above every object moves each by the count, both corners, offsets kept; the
/// chart's series follow their cells; the workbook reads back with the cells moved.
pub fn row_insert_above_moves_drawings_and_charts() -> Row {
    const ROW: &str = "row_insert_above_moves_drawings_and_charts";
    let b = book();
    let out = edit(&b, ins(1, 2)).map_err(|e| format!("{ROW}: the insert: {e}"))?;
    let got = anchors(&out);
    let want = vec![
        a(AnchorMode::TwoCell, "B9", "F13"),
        a(AnchorMode::OneCell, "D5", "E6"),
        a(AnchorMode::OneCell, "H4", "H4"),
    ];
    need(got == want, ROW, || format!("anchors {got:?}"))?;
    let d = part(&out, "xl/drawings/drawing1.xml");
    need(d.contains("<xdr:rowOff>19050</xdr:rowOff>"), ROW, || {
        "the offsets".into()
    })?;
    let c = part(&out, "xl/charts/chart1.xml");
    need(
        c.contains("<c:f>Data!$B$4:$B$8</c:f>") && c.contains("<c:f>Data!$A$4:$A$8</c:f>"),
        ROW,
        || "the chart's series didn't follow their cells".into(),
    )?;
    let wb = read(&out).map_err(|e| format!("{ROW}: {e}"))?;
    let v = wb.sheets[0]
        .cell(CellRef::parse("B4").unwrap())
        .map(|c| c.value.clone());
    need(
        v == Some(k2_mpc_xlsx::model::Value::Number("20".into())),
        ROW,
        || format!("B4 {v:?}"),
    )
}

/// An insert inside the chart (it moves and sizes) grows it; inside the shape that keeps its
/// size, refused; a delete before every object moves them up; a delete through one, refused.
pub fn row_inside_and_cut() -> Row {
    const ROW: &str = "row_inside_and_cut";
    let b = book();
    let out = edit(&b, ins(9, 1)).map_err(|e| format!("{ROW}: inside the chart: {e}"))?;
    let got = anchors(&out);
    need(
        got[0] == a(AnchorMode::TwoCell, "B7", "F12")
            && got[1] == a(AnchorMode::OneCell, "D3", "E4"),
        ROW,
        || format!("an insert inside the chart: {got:?}"),
    )?;
    match edit(&b, ins(4, 1)) {
        Err(e) if e.contains("keeps its size") => {}
        other => return Err(format!("{ROW}: inside the shape: {other:?}")),
    }
    match edit(&b, del(8, 1)) {
        Err(e) if e.contains("cuts through a drawing") => {}
        other => return Err(format!("{ROW}: a delete through the chart: {other:?}")),
    }
    let out = edit(&b, del(1, 1)).map_err(|e| format!("{ROW}: a delete above: {e}"))?;
    let got = anchors(&out);
    need(
        got == vec![
            a(AnchorMode::TwoCell, "B6", "F10"),
            a(AnchorMode::OneCell, "D2", "E3"),
            a(AnchorMode::OneCell, "H1", "H1"),
        ],
        ROW,
        || format!("a delete above: {got:?}"),
    )?;
    let c = part(&out, "xl/charts/chart1.xml");
    need(c.contains("<c:f>Data!$B$1:$B$5</c:f>"), ROW, || {
        "the chart after a delete".into()
    })
}

/// A sheet with a drawing and a chart can shift: no blocker, and the live import keeps its
/// anchors as keyed areas.
pub fn row_drawing_sheet_can_shift() -> Row {
    const ROW: &str = "row_drawing_sheet_can_shift";
    let b = book();
    let pkg = k2_mpc_xlsx::read::open_package(&b, &l()).map_err(|e| format!("{ROW}: {e}"))?;
    let wb = k2_mpc_xlsx::read::read_package(&pkg, &l()).map_err(|e| format!("{ROW}: {e}"))?;
    let blocked = k2_mpc_xlsx::shiftable::blockers(&pkg, &wb);
    need(blocked[0].is_empty(), ROW, || {
        format!("blockers {:?}", blocked[0])
    })?;
    let i = k2_mpc_xlsx::live::import(&b, &l()).map_err(|e| format!("{ROW}: {e:?}"))?;
    let shift = super::live::map_get(&i.content, k2_mpc_xlsx::live::SHEET_PROPS, "s1\u{1f}shift");
    need(shift.as_deref() == Some("1"), ROW, || {
        format!("shift {shift:?}")
    })?;
    let anchor = super::live::map_get(
        &i.content,
        k2_mpc_xlsx::live::SHEET_PROPS,
        "s1\u{1f}anchor/1",
    );
    need(
        anchor.as_deref().is_some_and(|v| v.starts_with("one:s1|")),
        ROW,
        || format!("anchor/1 {anchor:?}"),
    )
}

/// Live: a row insert inside the shape that keeps its size is refused before anything is
/// written; one above every object is made.
pub fn row_live_refuses_a_cut() -> Row {
    const ROW: &str = "row_live_refuses_a_cut";
    use super::live::*;
    let f = fx("drawcut", |_| {});
    f.write(&book());
    let s = f.open();
    let a = f.agent(&s, "atlas");
    let o = run_based(&s, a, &["rows", "insert", "@sheet:1", "4"])
        .map_err(|e| format!("{ROW}: {e:?}"))?;
    need(
        o.exit == 2 && stdout(&o).contains("xlsx_drawing_cut"),
        ROW,
        || format!("inside the shape: exit {} {}", o.exit, stdout(&o)),
    )?;
    let o = run_based(&s, a, &["rows", "insert", "@sheet:1", "1"])
        .map_err(|e| format!("{ROW}: {e:?}"))?;
    need(o.exit == 0, ROW, || {
        format!("above: exit {} {}", o.exit, stdout(&o))
    })
}

/// The workbook and what the shifts that move its drawing write, for the external checkers.
pub fn files() -> Vec<(String, Vec<u8>)> {
    let b = book();
    let mut out = vec![("drawing.xlsx".to_owned(), b.clone())];
    for (name, e) in [
        ("drawing-insert-above", ins(1, 2)),
        ("drawing-insert-inside", ins(9, 1)),
        ("drawing-delete-above", del(1, 1)),
    ] {
        out.push((format!("{name}.xlsx"), edit(&b, e).expect("the shift")));
    }
    out
}

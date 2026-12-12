//! Shifting a sheet with comments, ignored errors, protected ranges, page breaks and shapes
//! whose text is linked to a cell: the rows, shared by `tests/shift_notes.rs` and the planted
//! faults in `tests/mutants.rs`. Each returns `Err("<row>: ...")`.
//!
//! The workbook: `Data` (sheetId 1), rows 1 to 12, with comments on `B5` and `C9` (each a note
//! shape whose box moves and sizes with its cells: rows 4 to 8 and 8 to 12), ignored errors over
//! A1:A12, a protected range B2:B4, a row break after row 2 and a column break after column C,
//! a button (a form control) at G1:H2, and a shape at J1:K2 whose text is linked to `$B$10`; `Notes` (sheetId 2) with a shape linked
//! to `Data!$B$2`.

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::verbs::{apply, version_of, Edit};
use k2_mpc_xlsx::XlsxLimits;

use super::{inline, num, row, Book, SheetSpec, REL};

type Row = Result<(), String>;

const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const RNS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const CT_DRAWING: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
const CT_COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml";
const CT_VML: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const CT_THREADED: &str = "application/vnd.ms-excel.threadedcomments+xml";
const REL_THREADED: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";

fn rel(id: &str, ty: &str, target: &str) -> String {
    format!("<Relationship Id=\"{id}\" Type=\"{ty}\" Target=\"{target}\"/>")
}

fn linked_shape(id: u32, link: &str, (c0, r0, c1, r1): (u32, u32, u32, u32)) -> String {
    let corner = |t: &str, c: u32, r: u32| {
        format!("<xdr:{t}><xdr:col>{c}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{r}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{t}>")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<xdr:wsDr xmlns:xdr=\"{XDR}\" xmlns:a=\"{A}\" xmlns:r=\"{RNS}\"><xdr:twoCellAnchor>{}{}<xdr:sp macro=\"\" textlink=\"{link}\"><xdr:nvSpPr><xdr:cNvPr id=\"{id}\" name=\"Linked {id}\"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></xdr:spPr></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>",
        corner("from", c0, r0),
        corner("to", c1, r1)
    )
}

fn note_shape(n: u32, anchor: &str, row: u32, col: u32) -> String {
    format!("<v:shape id=\"_x0000_s{n}\" type=\"#_x0000_t202\" style=\"position:absolute;visibility:hidden\" fillcolor=\"#ffffe1\" o:insetmode=\"auto\"><v:fill color2=\"#ffffe1\"/><v:textbox/><x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{anchor}</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{row}</x:Row><x:Column>{col}</x:Column></x:ClientData></v:shape>")
}

/// A form control (a button running a macro, linked to no cell): a box that moves and sizes
/// with its cells, at G1:H2.
const BUTTON: &str = "<v:shape id=\"_x0000_s1027\" type=\"#_x0000_t201\" style=\"position:absolute\"><x:ClientData ObjectType=\"Button\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>6, 0, 0, 0, 7, 0, 1, 0</x:Anchor><x:PrintObject>False</x:PrintObject><x:AutoFill>False</x:AutoFill><x:TextHAlign>Center</x:TextHAlign><x:TextVAlign>Center</x:TextVAlign></x:ClientData></v:shape>";

fn vml() -> String {
    format!("<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\" data=\"1\"/></o:shapelayout><v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\"><v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>{}{}{}</xml>",
        note_shape(1025, "2, 15, 3, 10, 4, 15, 7, 4", 4, 1),
        note_shape(1026, "3, 15, 7, 10, 5, 15, 11, 4", 8, 2),
        BUTTON)
}

fn comments() -> String {
    let main = super::MAIN;
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<comments xmlns=\"{main}\"><authors><author>A</author></authors><commentList><comment ref=\"B5\" authorId=\"0\"><text><t>first</t></text></comment><comment ref=\"C9\" authorId=\"0\"><text><t>second</t></text></comment></commentList></comments>")
}

fn data_rows() -> String {
    (1..=12u32)
        .map(|r| {
            row(
                r,
                &[
                    inline(&format!("A{r}"), &format!("item {r}")),
                    num(&format!("B{r}"), &(r * 10).to_string()),
                    num(&format!("C{r}"), &r.to_string()),
                ],
            )
        })
        .collect()
}

/// The workbook (see the module's notes); `threaded` adds threaded comments on `B5` (with a
/// reply) and `C9`.
pub fn book(threaded: bool) -> Vec<u8> {
    let mut d = SheetSpec::new("Data", 1, &data_rows());
    d.after = "<protectedRanges><protectedRange name=\"p1\" sqref=\"B2:B4\"/></protectedRanges><rowBreaks count=\"1\" manualBreakCount=\"1\"><brk id=\"2\" max=\"16383\" man=\"1\"/></rowBreaks><colBreaks count=\"1\" manualBreakCount=\"1\"><brk id=\"3\" max=\"1048575\" man=\"1\"/></colBreaks><ignoredErrors><ignoredError sqref=\"A1:A12\" numberStoredAsText=\"1\"/></ignoredErrors><drawing r:id=\"rIdD\"/><legacyDrawing r:id=\"rIdV\"/>".into();
    let mut n = SheetSpec::new("Notes", 2, &row(1, &[inline("A1", "see")]));
    n.after = "<drawing r:id=\"rIdD\"/>".into();
    let mut b = Book::new(vec![d, n]);
    let mut rels = [
        rel("rIdD", &format!("{REL}drawing"), "../drawings/drawing1.xml"),
        rel(
            "rIdV",
            &format!("{REL}vmlDrawing"),
            "../drawings/vmlDrawing1.vml",
        ),
        rel("rIdC", &format!("{REL}comments"), "../comments1.xml"),
    ]
    .concat();
    if threaded {
        rels.push_str(&rel(
            "rIdT",
            REL_THREADED,
            "../threadedComments/threadedComment1.xml",
        ));
        let t = |id: &str, r: &str, parent: &str, text: &str| {
            format!("<threadedComment ref=\"{r}\" dT=\"2026-11-12T10:00:00.00\" personId=\"{{00000000-0000-0000-0000-000000000001}}\" id=\"{{00000000-0000-0000-0000-00000000000{id}}}\"{parent}><text>{text}</text></threadedComment>")
        };
        let body = [
            t("1", "B5", "", "first"),
            t(
                "2",
                "B5",
                " parentId=\"{00000000-0000-0000-0000-000000000001}\"",
                "reply",
            ),
            t("3", "C9", "", "second"),
        ]
        .concat();
        b.extra.push((
            "xl/threadedComments/threadedComment1.xml".into(),
            Some(CT_THREADED.into()),
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<ThreadedComments xmlns=\"http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments\">{body}</ThreadedComments>").into_bytes(),
        ));
    }
    b.extra.push((
        "xl/worksheets/_rels/sheet1.xml.rels".into(),
        None,
        super::rels_xml(&rels).into_bytes(),
    ));
    b.extra.push((
        "xl/worksheets/_rels/sheet2.xml.rels".into(),
        None,
        super::rels_xml(&rel(
            "rIdD",
            &format!("{REL}drawing"),
            "../drawings/drawing2.xml",
        ))
        .into_bytes(),
    ));
    b.extra.push((
        "xl/drawings/drawing1.xml".into(),
        Some(CT_DRAWING.into()),
        linked_shape(2, "$B$10", (9, 0, 10, 1)).into_bytes(),
    ));
    b.extra.push((
        "xl/drawings/drawing2.xml".into(),
        Some(CT_DRAWING.into()),
        linked_shape(2, "Data!$B$2", (0, 2, 1, 3)).into_bytes(),
    ));
    b.extra.push((
        "xl/drawings/vmlDrawing1.vml".into(),
        Some(CT_VML.into()),
        vml().into_bytes(),
    ));
    b.extra.push((
        "xl/comments1.xml".into(),
        Some(CT_COMMENTS.into()),
        comments().into_bytes(),
    ));
    b.bytes()
}

fn l() -> XlsxLimits {
    XlsxLimits::default()
}

fn edit(bytes: &[u8], e: Edit) -> Result<Vec<u8>, String> {
    apply(bytes, &version_of(bytes), &e, &l()).map_err(|x| x.to_string())
}

fn rows_op(insert: bool, at: u32, n: u32) -> Edit {
    let sheet = "Data".to_owned();
    if insert {
        Edit::InsertRows { sheet, at, n }
    } else {
        Edit::DeleteRows { sheet, at, n }
    }
}

fn part(bytes: &[u8], key: &str) -> String {
    let p = OpcPackage::open(bytes, &l().package).expect("a package");
    let k = key.to_ascii_lowercase();
    String::from_utf8(p.content(&k).expect("the part").to_vec()).expect("utf-8")
}

fn has(row: &str, bytes: &[u8], key: &str, wants: &[&str], not: &[&str]) -> Row {
    let t = part(bytes, key);
    for w in wants {
        if !t.contains(w) {
            return Err(format!("{row}: {key} lacks {w:?}"));
        }
    }
    for w in not {
        if t.contains(w) {
            return Err(format!("{row}: {key} still holds {w:?}"));
        }
    }
    Ok(())
}

const SHEET: &str = "xl/worksheets/sheet1.xml";
const VML: &str = "xl/drawings/vmlDrawing1.vml";
const COMMENTS: &str = "xl/comments1.xml";

/// An insert above everything: the comments' cells and note shapes, the ignored errors, the
/// protected range, the row break and both shapes' cell links move; the column break stays.
pub fn row_insert_moves_comments_ranges_breaks_and_links() -> Row {
    const ROW: &str = "row_insert_moves_comments_ranges_breaks_and_links";
    let out = edit(&book(false), rows_op(true, 1, 2)).map_err(|e| format!("{ROW}: {e}"))?;
    has(
        ROW,
        &out,
        COMMENTS,
        &["ref=\"B7\"", "ref=\"C11\""],
        &["ref=\"B5\""],
    )?;
    has(
        ROW,
        &out,
        VML,
        &[
            "<x:Row>6</x:Row>",
            "<x:Row>10</x:Row>",
            "<x:Anchor>2, 15, 5, 10, 4, 15, 9, 4</x:Anchor>",
            "<x:Anchor>3, 15, 9, 10, 5, 15, 13, 4</x:Anchor>",
            "<x:Anchor>6, 0, 2, 0, 7, 0, 3, 0</x:Anchor>",
        ],
        &[],
    )?;
    has(
        ROW,
        &out,
        SHEET,
        &[
            "sqref=\"A3:A14\"",
            "sqref=\"B4:B6\"",
            "<brk id=\"4\"",
            "<brk id=\"3\"",
        ],
        &[],
    )?;
    has(
        ROW,
        &out,
        "xl/drawings/drawing1.xml",
        &["textlink=\"$B$12\""],
        &[],
    )?;
    has(
        ROW,
        &out,
        "xl/drawings/drawing2.xml",
        &["textlink=\"Data!$B$4\""],
        &[],
    )
}

/// A delete through a commented cell takes the comment with it (its note shape too); the
/// others move up.
pub fn row_delete_takes_the_comment() -> Row {
    const ROW: &str = "row_delete_takes_the_comment";
    let out = edit(&book(false), rows_op(false, 5, 1)).map_err(|e| format!("{ROW}: {e}"))?;
    has(
        ROW,
        &out,
        COMMENTS,
        &["ref=\"C8\"", "<t>second</t>"],
        &["<t>first</t>", "ref=\"B5\""],
    )?;
    has(
        ROW,
        &out,
        VML,
        &["<x:Row>7</x:Row>"],
        &["_x0000_s1025", "<x:Row>4</x:Row>"],
    )?;
    has(
        ROW,
        &out,
        SHEET,
        &["sqref=\"A1:A11\"", "<brk id=\"2\""],
        &[],
    )?;
    let wb = k2_mpc_xlsx::read(&out).map_err(|e| format!("{ROW}: {e}"))?;
    let cells: Vec<_> = wb.sheets[0]
        .notes
        .iter()
        .flat_map(|n| &n.notes)
        .map(|n| n.cell.to_string())
        .collect();
    if cells != ["C8"] {
        return Err(format!("{ROW}: comments read back on {cells:?}"));
    }
    Ok(())
}

/// Threaded comments: their cells move, and a delete through one takes it and its replies.
pub fn row_threaded_comments() -> Row {
    const ROW: &str = "row_threaded_comments";
    const T: &str = "xl/threadedComments/threadedComment1.xml";
    let b = book(true);
    let out = edit(&b, rows_op(true, 1, 1)).map_err(|e| format!("{ROW}: {e}"))?;
    has(
        ROW,
        &out,
        T,
        &["ref=\"B6\"", "ref=\"C10\""],
        &["ref=\"B5\""],
    )?;
    let out = edit(&b, rows_op(false, 5, 1)).map_err(|e| format!("{ROW}: {e}"))?;
    has(ROW, &out, T, &["ref=\"C8\""], &["reply", "ref=\"B5\""])
}

/// What can't move exactly is refused: a delete through a note box whose cell stays, an insert
/// between a page break and the row below it, a delete beside a break.
pub fn row_refusals() -> Row {
    const ROW: &str = "row_refusals";
    let b = book(false);
    for (op, want) in [
        (rows_op(false, 6, 1), "cuts through a drawing"),
        (rows_op(true, 3, 1), "between a page break"),
        (rows_op(false, 3, 1), "beside a page break"),
    ] {
        match edit(&b, op.clone()) {
            Err(e) if e.contains(want) => {}
            other => return Err(format!("{ROW}: {op:?}: {:?}", other.map(|_| "written"))),
        }
    }
    Ok(())
}

/// Both sheets can shift: no blockers left.
pub fn row_no_blockers() -> Row {
    const ROW: &str = "row_no_blockers";
    let b = book(true);
    let pkg = k2_mpc_xlsx::read::open_package(&b, &l()).map_err(|e| format!("{ROW}: {e}"))?;
    let wb = k2_mpc_xlsx::read::read_package(&pkg, &l()).map_err(|e| format!("{ROW}: {e}"))?;
    let blocked = k2_mpc_xlsx::shiftable::blockers(&pkg, &wb);
    if blocked.iter().any(|b| !b.is_empty()) {
        return Err(format!("{ROW}: blockers {blocked:?}"));
    }
    Ok(())
}

/// Live: the same refusals before anything is written (a note box cut, a page break), and a
/// delete through a commented cell takes the comment's fields.
pub fn row_live_refusals() -> Row {
    const ROW: &str = "row_live_refusals";
    use super::live::*;
    let f = fx("notes", |_| {});
    f.write(&book(false));
    let s = f.open();
    let a = f.agent(&s, "atlas");
    let p = f.person(&s);
    for (call, code) in [
        (["rows", "delete", "@sheet:1", "6"], "xlsx_note_cut"),
        (["rows", "insert", "@sheet:1", "3"], "xlsx_break_cut"),
    ] {
        let o = run_based(&s, a, &call).map_err(|e| format!("{ROW}: {e:?}"))?;
        if o.exit != 2 || !stdout(&o).contains(code) {
            return Err(format!("{ROW}: {call:?}: exit {} {}", o.exit, stdout(&o)));
        }
    }
    let c = content(&s, p);
    if map_get(&c, k2_mpc_xlsx::live::SHEET_PROPS, "s1\u{1f}notecell/0").is_none() {
        return Err(format!("{ROW}: no notecell/0 after the import"));
    }
    let o = run_based(&s, a, &["rows", "delete", "@sheet:1", "5"])
        .map_err(|e| format!("{ROW}: {e:?}"))?;
    if o.exit != 0 {
        return Err(format!("{ROW}: a delete through B5: {}", stdout(&o)));
    }
    let c = content(&s, p);
    if map_get(&c, k2_mpc_xlsx::live::SHEET_PROPS, "s1\u{1f}notecell/0").is_some() {
        return Err(format!(
            "{ROW}: the comment's fields stayed after its cell went"
        ));
    }
    Ok(())
}

/// The workbook and its shifted files, for the external checkers.
pub fn files() -> Vec<(String, Vec<u8>)> {
    let b = book(false);
    vec![
        ("notes.xlsx".to_owned(), b.clone()),
        (
            "notes-insert-above.xlsx".to_owned(),
            edit(&b, rows_op(true, 1, 2)).expect("the insert"),
        ),
        (
            "notes-delete-commented.xlsx".to_owned(),
            edit(&b, rows_op(false, 5, 1)).expect("the delete"),
        ),
    ]
}

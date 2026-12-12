//! An empty workbook to start from: [`empty_workbook`] writes a `.xlsx` with one empty
//! worksheet, named as asked, and a styles part with the one default cell format. It holds no
//! cell, no shared strings, no document properties and nothing that names a person, a time or a
//! machine.
//!
//! The worksheet is the one `sheet add` writes; the package is written by the shared package
//! layer's zip writer (`k2_mpc_opc::zip::write`, every entry new: deflated, with a fixed time),
//! so the same name gives the same bytes. It reads back through this pack's own reader
//! ([`crate::read()`]) as one sheet with no cells.

use k2_mpc_opc::xml::{escape_attr, R};
use k2_mpc_opc::zip::{self, Package, Source};
use k2_mpc_opc::{Decline, Limits};

use crate::mutant;
use crate::read::{sheet_name_ok, MAIN};

/// The sheet's name when none is asked for.
pub const DEFAULT_SHEET: &str = "Sheet1";

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

/// Whether `name` is a sheet name the format allows (1 to 31 characters, none of
/// `: \ / ? * [ ]`, not starting or ending with `'`): the rule `sheet add` keeps.
pub fn sheet_name_allowed(name: &str) -> bool {
    sheet_name_ok(name)
}

fn rels(list: &[(&str, &str, &str)]) -> String {
    let items: String = list
        .iter()
        .map(|(id, ty, t)| format!("<Relationship Id=\"{id}\" Type=\"{REL}{ty}\" Target=\"{t}\"/>"))
        .collect();
    format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{items}</Relationships>")
}

fn workbook(sheet: &str) -> String {
    let sheets = if mutant::active("EmptyBookNoSheet") {
        String::new()
    } else {
        format!(
            "<sheet name=\"{}\" sheetId=\"1\" r:id=\"rId1\"/>",
            escape_attr(sheet)
        )
    };
    format!(
        "{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{R}\"><workbookPr/><bookViews><workbookView/></bookViews><sheets>{sheets}</sheets></workbook>"
    )
}

fn worksheet() -> String {
    if mutant::active("EmptyBookCellWritten") {
        return format!(
            "{HEAD}<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{R}\"><sheetData><row r=\"1\"><c r=\"A1\"><v>0</v></c></row></sheetData></worksheet>"
        );
    }
    crate::verbs::empty_sheet()
}

fn styles() -> String {
    format!(
        "{HEAD}<styleSheet xmlns=\"{MAIN}\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/><family val=\"2\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>"
    )
}

/// Every part of the empty workbook with its one sheet named `sheet`, in the order they are
/// written: the content types first. `sheet` is written as given (checked by
/// [`empty_workbook`]).
pub fn parts(sheet: &str) -> Vec<(String, Vec<u8>)> {
    let types: String = [
        ("/xl/workbook.xml", "sheet.main+xml"),
        ("/xl/worksheets/sheet1.xml", "worksheet+xml"),
        ("/xl/styles.xml", "styles+xml"),
    ]
    .iter()
    .map(|(p, t)| format!("<Override PartName=\"{p}\" ContentType=\"{CT}{t}\"/>"))
    .collect();
    let content_types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>{types}</Types>"
    );
    let out: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", content_types),
        (
            "_rels/.rels",
            rels(&[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        ("xl/workbook.xml", workbook(sheet)),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                ("rId1", "worksheet", "worksheets/sheet1.xml"),
                ("rId2", "styles", "styles.xml"),
            ]),
        ),
        ("xl/worksheets/sheet1.xml", worksheet()),
        ("xl/styles.xml", styles()),
    ];
    out.into_iter()
        .map(|(n, c)| (n.to_owned(), c.into_bytes()))
        .collect()
}

/// A zip with no entries: its end record alone. The template [`zip::write`] takes the end
/// record from.
static EMPTY_ZIP: [u8; 22] = [
    0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// The empty workbook's bytes, its one sheet named `sheet`: [`parts`] written by the package
/// layer as new entries. A name [`sheet_name_allowed`] refuses is declined `sheet_name`.
pub fn empty_workbook(sheet: &str) -> Result<Vec<u8>, Decline> {
    if !sheet_name_allowed(sheet) {
        return Err(Decline::new(
            "sheet_name",
            format!("{sheet:?} isn't a sheet name the format allows"),
        ));
    }
    let template = Package::read(&EMPTY_ZIP, &Limits::default())?;
    let parts = parts(sheet);
    let items: Vec<Source<'_, '_>> = parts
        .iter()
        .map(|(n, c)| Source::New(n.as_str(), c.as_slice()))
        .collect();
    zip::write(&template, &items)
}

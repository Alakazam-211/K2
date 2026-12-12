//! Reading a workbook into the model ([`read`]), through the shared package layer.
//!
//! The order: the package (the layer's own refusals, plus macros); the main part, which must
//! be a transitional workbook; `workbook.xml` (sheets, defined names, `date1904`); the shared
//! strings and the count of cell formats; each sheet (rows, cells, formulas, column formats,
//! merged ranges, tables); then the keys ([`crate::keys`]).
//!
//! **Refusals**, each a typed [`XlsxError`]:
//!
//! | Code | What |
//! |---|---|
//! | the package layer's | a bad zip, a `DOCTYPE`, UTF-16 XML, an encrypted package, no content types... |
//! | `macros` | a macro-enabled main part, a macro sheet, a `vbaProject.bin` part |
//! | `not_workbook` | a template, the binary format, no workbook part, another document type |
//! | `strict` | Strict relationships or namespaces |
//! | `malformed` | a broken rule: rows or cells out of order, a cell outside its row, a shared string or cell format past its table, a repeated sheet ID, sheet name or table ID, a shared formula member before its group, a formula that can't be scanned, a bad number, a part that is missing or of the wrong type... |
//! | `unknown` | an element where only rows or cells may be, a cell type, sheet state or formula type the format doesn't define |
//! | `over_limit` | any of [`XlsxLimits`] |
//!
//! Elements the model doesn't hold (views, conditional formats, validations, hyperlinks,
//! drawings, extensions...) are carried by the part's bytes, never read.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use k2_mpc_opc::xml::{self, R};
use k2_mpc_opc::{Change, Decline, OpcPackage};
use roxmltree::{Document, Node};

use crate::addr::{row_from_digits, Area, CellRef, MAX_COL, MAX_ROW};
use crate::error::XlsxError;
use crate::formula::{self, FormulaError, Parsed};
use crate::keys::{Axis, AxisKey, SheetKey};
use crate::limits::XlsxLimits;
use crate::model::{
    Cell, ColSpec, DefinedName, Formula, FormulaKind, Row, Sheet, SheetKind, Table, TableColumn,
    TextSource, Value, Visibility, Workbook,
};

/// SpreadsheetML's transitional namespace.
pub const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// SpreadsheetML's Strict namespace (refused).
pub const MAIN_STRICT: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";

const REL_BASE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const REL_OFFICE_STRICT: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";

const CT_MAIN: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
const CT_TEMPLATE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml";
const CT_MACRO_MAIN: &[&str] = &[
    "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
    "application/vnd.ms-excel.template.macroEnabled.main+xml",
    "application/vnd.ms-excel.addin.macroEnabled.main+xml",
];
const CT_BINARY: &str = "application/vnd.ms-excel.sheet.binary.macroEnabled.main";
const CT_WORKSHEET: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
const CT_CHARTSHEET: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml";
const CT_DIALOGSHEET: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.dialogsheet+xml";
const CT_MACROSHEETS: &[&str] = &[
    "application/vnd.ms-excel.macrosheet+xml",
    "application/vnd.ms-excel.intlmacrosheet+xml",
];
const CT_TABLE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml";
const CT_SST: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml";
const CT_STYLES: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";

fn rel(kind: &str) -> String {
    format!("{REL_BASE}{kind}")
}

/// Read a workbook under the default limits.
pub fn read(bytes: &[u8]) -> Result<Workbook, XlsxError> {
    read_with(bytes, &XlsxLimits::default())
}

/// Open the package, with this pack's refusal of macro parts.
pub fn open_package<'a>(bytes: &'a [u8], limits: &XlsxLimits) -> Result<OpcPackage<'a>, XlsxError> {
    let opened = OpcPackage::open_with(bytes, &limits.package, |n, _| {
        let lower = n.to_ascii_lowercase();
        let file = lower.rsplit('/').next().unwrap_or("");
        if file == "vbaproject.bin" || file == "vbaprojectsignature.bin" {
            Err(Decline::new("macros", "a macro project part"))
        } else {
            Ok(())
        }
    });
    match opened {
        Ok(p) => Ok(p),
        Err(d) if d.code == "macros" => Err(XlsxError::Macros),
        Err(d) => Err(XlsxError::Package(d)),
    }
}

/// The package written back untouched, after the workbook reads: the same bytes, through the
/// package layer's splicing writer (nothing changed, every entry raw). What a merge with no
/// change writes.
pub fn passthrough(bytes: &[u8], limits: &XlsxLimits) -> Result<Vec<u8>, XlsxError> {
    let pkg = open_package(bytes, limits)?;
    read_package(&pkg, limits)?;
    Ok(pkg.write(&BTreeMap::<String, Change>::new())?)
}

/// Read a workbook under `limits`.
pub fn read_with(bytes: &[u8], limits: &XlsxLimits) -> Result<Workbook, XlsxError> {
    let pkg = open_package(bytes, limits)?;
    read_package(&pkg, limits)
}

/// Read the workbook an open package holds.
pub fn read_package(pkg: &OpcPackage<'_>, limits: &XlsxLimits) -> Result<Workbook, XlsxError> {
    let lim = &limits.package;
    let main = main_part(pkg, limits)?;
    let main_name = pkg.parts[&main].name.clone();
    let mut ctx = Ctx {
        limits,
        cells: 0,
        rows: 0,
        merges: 0,
    };

    // the workbook part
    let raw = read_workbook_part(&main_name, pkg.content(&main).unwrap_or_default(), limits)?;
    let rels = pkg
        .relationships(&main_name, lim)?
        .ok_or_else(|| XlsxError::malformed(&main_name, "the workbook has no relationships"))?;
    let by_id = rels
        .by_id()
        .ok_or_else(|| XlsxError::malformed(&main_name, "a relationship ID repeats"))?;

    // shared strings and styles
    let mut shared_strings = Vec::new();
    let mut shared_strings_part = None;
    if let Some(r) = rels.of_type(&rel("sharedStrings")) {
        let key = part_target(pkg, &main_name, r, CT_SST)?;
        let p = &pkg.parts[&key];
        shared_strings = read_shared_strings(&p.name, &p.content, limits)?;
        shared_strings_part = Some(p.name.clone());
    }
    let mut cell_formats = None;
    let mut styles_part = None;
    if let Some(r) = rels.of_type(&rel("styles")) {
        let key = part_target(pkg, &main_name, r, CT_STYLES)?;
        let p = &pkg.parts[&key];
        cell_formats = Some(count_cell_formats(&p.name, &p.content, lim)?);
        styles_part = Some(p.name.clone());
    }
    ctx_check_names(&raw, &main_name)?;

    // the sheets
    let mut sheets = Vec::with_capacity(raw.sheets.len());
    let mut tables: Vec<Table> = Vec::new();
    let mut table_ids = BTreeSet::new();
    for (i, s) in raw.sheets.iter().enumerate() {
        let r = by_id.get(s.rel_id.as_str()).ok_or_else(|| {
            XlsxError::malformed(&main_name, format!("sheet {} names no relationship", i + 1))
        })?;
        let key = r
            .target_key(&main_name)
            .filter(|k| pkg.parts.contains_key(k));
        let key = key.ok_or_else(|| {
            XlsxError::malformed(&main_name, format!("sheet {}'s part is missing", i + 1))
        })?;
        let part = &pkg.parts[&key];
        let ct = pkg.content_type(&key).unwrap_or("");
        let kind = if ct == CT_WORKSHEET {
            SheetKind::Worksheet
        } else if ct == CT_CHARTSHEET {
            SheetKind::Chartsheet
        } else if ct == CT_DIALOGSHEET {
            SheetKind::Dialogsheet
        } else if CT_MACROSHEETS.contains(&ct) {
            return Err(XlsxError::Macros);
        } else {
            return Err(XlsxError::unknown(&part.name, "sheet content type"));
        };
        let mut sheet = Sheet {
            key: SheetKey::of_sheet_id(s.sheet_id),
            sheet_id: s.sheet_id,
            name: s.name.clone(),
            state: s.state,
            kind,
            part: part.name.clone(),
            rel_id: s.rel_id.clone(),
            rows: Vec::new(),
            cols: Vec::new(),
            merges: Vec::new(),
            dimension: None,
            tables: Vec::new(),
            row_axis: Axis::mint('r', Vec::new()),
            col_axis: Axis::mint('c', Vec::new()),
            drawing: None,
            notes: None,
            breaks: crate::pagebreak::Breaks::default(),
        };
        if kind == SheetKind::Worksheet {
            let ws = read_worksheet(
                &part.name,
                &part.content,
                &shared_strings,
                cell_formats,
                &mut ctx,
            )?;
            sheet.rows = ws.rows;
            sheet.cols = ws.cols;
            sheet.merges = ws.merges;
            sheet.dimension = ws.dimension;
            sheet.breaks = ws.breaks;
            sheet.notes = crate::notes::read(pkg, &part.name, ws.legacy_rel.as_deref(), lim);
            // the drawing's anchors (read leniently: one that doesn't read refuses shifts)
            if let Some(dr) = pkg.relationships(&part.name, lim)?.and_then(|r| {
                r.of_type(&rel("drawing"))
                    .and_then(|x| x.target_key(&part.name))
            }) {
                sheet.drawing = Some(match pkg.parts.get(&dr) {
                    Some(p) => crate::drawing::read(&p.name, &p.content, lim),
                    None => crate::drawing::Drawing {
                        part: dr,
                        unreadable: true,
                        ..Default::default()
                    },
                });
            }
            if !ws.table_rels.is_empty() {
                let srels = pkg.relationships(&part.name, lim)?.ok_or_else(|| {
                    XlsxError::malformed(&part.name, "tables with no relationships part")
                })?;
                let sby = srels
                    .by_id()
                    .ok_or_else(|| XlsxError::malformed(&part.name, "a relationship ID repeats"))?;
                for rid in &ws.table_rels {
                    let tr = sby.get(rid.as_str()).ok_or_else(|| {
                        XlsxError::malformed(&part.name, "a table part names no relationship")
                    })?;
                    let tkey = part_target(pkg, &part.name, tr, CT_TABLE)?;
                    let tp = &pkg.parts[&tkey];
                    if tables.len() >= limits.max_tables {
                        return Err(XlsxError::over("tables", limits.max_tables as u64));
                    }
                    let t = read_table(&tp.name, &tp.content, i, lim)?;
                    if !table_ids.insert(t.id) {
                        return Err(XlsxError::malformed(&tp.name, "a table ID repeats"));
                    }
                    sheet.tables.push(tables.len());
                    tables.push(t);
                }
            }
        }
        sheets.push(sheet);
    }

    // defined names
    let mut names = Vec::with_capacity(raw.names.len());
    for n in raw.names {
        if let Some(s) = n.scope {
            if s >= sheets.len() {
                return Err(XlsxError::malformed(
                    &main_name,
                    "a defined name's localSheetId is past the last sheet",
                ));
            }
        }
        let parsed = parse_formula(&main_name, &n.text, limits)?;
        let r1c1 = formula::r1c1(&n.text, &parsed, CellRef { row: 1, col: 1 });
        names.push(DefinedName {
            name: n.name,
            scope: n.scope,
            hidden: n.hidden,
            text: n.text,
            refs: parsed.refs,
            r1c1,
        });
    }

    let mut wb = Workbook {
        part: main_name,
        sheets,
        names,
        tables,
        shared_strings,
        cell_formats,
        date1904: raw.date1904,
        recalc_on_load: raw.recalc_on_load,
        shared_strings_part,
        styles_part,
    };
    assign_keys(&mut wb);
    Ok(wb)
}

struct Ctx<'l> {
    limits: &'l XlsxLimits,
    cells: u64,
    rows: u64,
    merges: usize,
}

/// The main part's key, after the checks that it is a transitional workbook.
fn main_part(pkg: &OpcPackage<'_>, limits: &XlsxLimits) -> Result<String, XlsxError> {
    let rels = pkg.relationships("", &limits.package)?;
    let Some(rels) = rels else {
        return Err(XlsxError::NotWorkbook {
            what: "no_workbook",
        });
    };
    let Some(r) = rels.of_type(&rel("officeDocument")) else {
        if rels.of_type(REL_OFFICE_STRICT).is_some() {
            return Err(XlsxError::Strict);
        }
        return Err(XlsxError::NotWorkbook {
            what: "no_workbook",
        });
    };
    let key = r
        .target_key("")
        .filter(|k| pkg.parts.contains_key(k))
        .ok_or_else(|| XlsxError::malformed("_rels/.rels", "the main part is missing"))?;
    let ct = pkg.content_type(&key).unwrap_or("");
    if ct == CT_MAIN {
        Ok(key)
    } else if CT_MACRO_MAIN.contains(&ct) {
        Err(XlsxError::Macros)
    } else if ct == CT_TEMPLATE {
        Err(XlsxError::NotWorkbook { what: "template" })
    } else if ct == CT_BINARY {
        Err(XlsxError::NotWorkbook { what: "binary" })
    } else {
        Err(XlsxError::NotWorkbook { what: "other" })
    }
}

/// A relationship's target from `source`, which must be in the package with content type `ct`.
fn part_target(
    pkg: &OpcPackage<'_>,
    source: &str,
    r: &k2_mpc_opc::rels::Relationship,
    ct: &str,
) -> Result<String, XlsxError> {
    let key = r
        .target_key(source)
        .filter(|k| pkg.parts.contains_key(k))
        .ok_or_else(|| {
            XlsxError::malformed(
                source,
                format!("relationship {} names a missing part", r.id),
            )
        })?;
    if pkg.content_type(&key) != Some(ct) {
        return Err(XlsxError::malformed(
            &pkg.parts[&key].name,
            "the part's content type is not its relationship's",
        ));
    }
    Ok(key)
}

/// An element of SpreadsheetML's namespace with this local name.
fn is_main(n: &Node<'_, '_>, local: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(MAIN) && n.tag_name().name() == local
}

fn in_main(n: &Node<'_, '_>) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(MAIN)
}

/// Check a part's root element: SpreadsheetML's `local`, or a refusal.
fn check_root(part: &str, doc: &Document<'_>, local: &str) -> Result<(), XlsxError> {
    let root = doc.root_element();
    match root.tag_name().namespace() {
        Some(MAIN) if root.tag_name().name() == local => Ok(()),
        Some(MAIN_STRICT) => Err(XlsxError::Strict),
        _ => Err(XlsxError::malformed(
            part,
            format!("the root is not {local}"),
        )),
    }
}

/// The text children of an element, joined.
fn text_of(n: &Node<'_, '_>) -> String {
    let mut s = String::new();
    for c in n.children() {
        if c.is_text() {
            s.push_str(c.text().unwrap_or(""));
        }
    }
    s
}

/// `_xHHHH_` escapes undone (the format's way to write a character XML can't hold).
pub fn unescape_xstring(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_owned();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_'
            && i + 7 <= b.len()
            && b[i + 1] == b'x'
            && b[i + 6] == b'_'
            && b[i + 2..i + 6].iter().all(u8::is_ascii_hexdigit)
        {
            let hex = &s[i + 2..i + 6];
            if let Some(c) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                out.push(c);
                i += 7;
                continue;
            }
        }
        let c = s[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn parse_u32(part: &str, what: &str, v: &str) -> Result<u32, XlsxError> {
    if v.is_empty() || v.len() > 10 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(XlsxError::malformed(part, format!("a bad {what}")));
    }
    v.parse()
        .map_err(|_| XlsxError::malformed(part, format!("a bad {what}")))
}

fn parse_bool(part: &str, what: &str, v: Option<&str>) -> Result<bool, XlsxError> {
    match v {
        None => Ok(false),
        Some("1") | Some("true") => Ok(true),
        Some("0") | Some("false") => Ok(false),
        Some(_) => Err(XlsxError::malformed(part, format!("a bad {what}"))),
    }
}

fn parse_formula(part: &str, text: &str, limits: &XlsxLimits) -> Result<Parsed, XlsxError> {
    if text.len() > limits.max_formula_bytes {
        return Err(XlsxError::over(
            "bytes in a formula",
            limits.max_formula_bytes as u64,
        ));
    }
    formula::parse(text, limits.max_formula_refs).map_err(|e| match e {
        FormulaError::TooManyRefs => {
            XlsxError::over("references in a formula", limits.max_formula_refs as u64)
        }
        e => XlsxError::malformed(part, format!("a formula that can't be scanned: {e}")),
    })
}

// ----- workbook.xml -----

struct RawSheet {
    name: String,
    sheet_id: u32,
    state: Visibility,
    rel_id: String,
}

struct RawName {
    name: String,
    scope: Option<usize>,
    hidden: bool,
    text: String,
}

struct RawWorkbook {
    sheets: Vec<RawSheet>,
    names: Vec<RawName>,
    date1904: bool,
    recalc_on_load: bool,
}

fn read_workbook_part(
    part: &str,
    bytes: &[u8],
    limits: &XlsxLimits,
) -> Result<RawWorkbook, XlsxError> {
    let doc = xml::parse_part(part, bytes, &limits.package)?;
    check_root(part, &doc, "workbook")?;
    let mut out = RawWorkbook {
        sheets: Vec::new(),
        names: Vec::new(),
        date1904: false,
        recalc_on_load: false,
    };
    for c in doc.root_element().children().filter(in_main) {
        match c.tag_name().name() {
            "workbookPr" => out.date1904 = parse_bool(part, "date1904", c.attribute("date1904"))?,
            // read leniently: `1` or `true` asks for a recalculation; anything else doesn't,
            // and never refuses the file
            "calcPr" => {
                out.recalc_on_load = matches!(c.attribute("fullCalcOnLoad"), Some("1" | "true"))
            }
            "sheets" => {
                for s in c.children().filter(in_main) {
                    if s.tag_name().name() != "sheet" {
                        return Err(XlsxError::unknown(part, "element in sheets"));
                    }
                    if out.sheets.len() >= limits.max_sheets {
                        return Err(XlsxError::over("sheets", limits.max_sheets as u64));
                    }
                    let name = s
                        .attribute("name")
                        .ok_or_else(|| XlsxError::malformed(part, "a sheet with no name"))?;
                    let id = s
                        .attribute("sheetId")
                        .ok_or_else(|| XlsxError::malformed(part, "a sheet with no sheetId"))?;
                    let sheet_id = parse_u32(part, "sheetId", id)?;
                    if sheet_id == 0 {
                        return Err(XlsxError::malformed(part, "a sheetId of 0"));
                    }
                    let state = match s.attribute("state") {
                        None | Some("visible") => Visibility::Visible,
                        Some("hidden") => Visibility::Hidden,
                        Some("veryHidden") => Visibility::VeryHidden,
                        Some(_) => return Err(XlsxError::unknown(part, "sheet state")),
                    };
                    let rel_id = s
                        .attribute((R, "id"))
                        .ok_or_else(|| XlsxError::malformed(part, "a sheet with no r:id"))?;
                    out.sheets.push(RawSheet {
                        name: name.to_owned(),
                        sheet_id,
                        state,
                        rel_id: rel_id.to_owned(),
                    });
                }
            }
            "definedNames" => {
                for d in c.children().filter(in_main) {
                    if d.tag_name().name() != "definedName" {
                        return Err(XlsxError::unknown(part, "element in definedNames"));
                    }
                    if out.names.len() >= limits.max_names {
                        return Err(XlsxError::over("defined names", limits.max_names as u64));
                    }
                    let name = d.attribute("name").unwrap_or("");
                    if name.is_empty() {
                        return Err(XlsxError::malformed(part, "a defined name with no name"));
                    }
                    let scope = match d.attribute("localSheetId") {
                        None => None,
                        Some(v) => Some(parse_u32(part, "localSheetId", v)? as usize),
                    };
                    out.names.push(RawName {
                        name: name.to_owned(),
                        scope,
                        hidden: parse_bool(part, "hidden", d.attribute("hidden"))?,
                        text: text_of(&d),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// A sheet name the format allows: 1 to 31 characters, none of `: \ / ? * [ ]`, not starting
/// or ending with `'`.
pub(crate) fn sheet_name_ok(name: &str) -> bool {
    let n = name.chars().count();
    (1..=31).contains(&n)
        && !name.contains([':', '\\', '/', '?', '*', '[', ']'])
        && !name.starts_with('\'')
        && !name.ends_with('\'')
}

/// Sheet names: the format's rules, and unique (ignoring case); sheet IDs unique; defined names
/// unique in their scope (ignoring case).
fn ctx_check_names(raw: &RawWorkbook, part: &str) -> Result<(), XlsxError> {
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for (i, s) in raw.sheets.iter().enumerate() {
        if !sheet_name_ok(&s.name) {
            return Err(XlsxError::malformed(
                part,
                format!("sheet {} has a name the format doesn't allow", i + 1),
            ));
        }
        if !names.insert(s.name.to_lowercase()) {
            return Err(XlsxError::malformed(part, "a sheet name repeats"));
        }
        if !ids.insert(s.sheet_id) {
            return Err(XlsxError::malformed(part, "a sheetId repeats"));
        }
    }
    let mut defined = BTreeSet::new();
    for d in &raw.names {
        if !defined.insert((d.scope, d.name.to_lowercase())) {
            return Err(XlsxError::malformed(
                part,
                "a defined name repeats in its scope",
            ));
        }
    }
    Ok(())
}

// ----- shared strings and styles -----

/// The text of a string item (`si`, or an inline `is`): its `t`, or its runs' `t`s joined;
/// phonetic runs (`rPh`) left out.
fn string_item(n: &Node<'_, '_>) -> String {
    let mut s = String::new();
    for c in n.children().filter(in_main) {
        match c.tag_name().name() {
            "t" => s.push_str(&text_of(&c)),
            "r" => {
                for t in c.children().filter(|x| is_main(x, "t")) {
                    s.push_str(&text_of(&t));
                }
            }
            _ => {}
        }
    }
    unescape_xstring(&s)
}

fn read_shared_strings(
    part: &str,
    bytes: &[u8],
    limits: &XlsxLimits,
) -> Result<Vec<String>, XlsxError> {
    let doc = xml::parse_part(part, bytes, &limits.package)?;
    check_root(part, &doc, "sst")?;
    let mut out = Vec::new();
    for si in doc.root_element().children().filter(in_main) {
        if si.tag_name().name() != "si" {
            continue;
        }
        if out.len() >= limits.max_shared_strings {
            return Err(XlsxError::over(
                "shared strings",
                limits.max_shared_strings as u64,
            ));
        }
        let s = string_item(&si);
        if s.len() > limits.max_string_bytes {
            return Err(XlsxError::over(
                "bytes in a string",
                limits.max_string_bytes as u64,
            ));
        }
        out.push(s);
    }
    Ok(out)
}

fn count_cell_formats(
    part: &str,
    bytes: &[u8],
    lim: &k2_mpc_opc::Limits,
) -> Result<u32, XlsxError> {
    let doc = xml::parse_part(part, bytes, lim)?;
    check_root(part, &doc, "styleSheet")?;
    let n = doc
        .root_element()
        .children()
        .find(|c| is_main(c, "cellXfs"))
        .map_or(0, |x| x.children().filter(|c| is_main(c, "xf")).count());
    Ok(n as u32)
}

// ----- a worksheet -----

struct RawWorksheet {
    rows: Vec<Row>,
    cols: Vec<ColSpec>,
    merges: Vec<Area>,
    dimension: Option<String>,
    table_rels: Vec<String>,
    /// `legacyDrawing`'s relationship (the comments' note shapes).
    legacy_rel: Option<String>,
    /// Page breaks: (row breaks, column breaks).
    breaks: crate::pagebreak::Breaks,
}

/// A shared formula group's first cell: where it is, its text and references.
struct Group {
    at: CellRef,
    text: String,
    parsed: Parsed,
}

fn style_index(
    part: &str,
    v: Option<&str>,
    cell_formats: Option<u32>,
) -> Result<Option<u32>, XlsxError> {
    let Some(v) = v else {
        return Ok(None);
    };
    let s = parse_u32(part, "style index", v)?;
    if s >= cell_formats.unwrap_or(0) {
        return Err(XlsxError::malformed(
            part,
            "a style index past the cell formats",
        ));
    }
    Ok(Some(s))
}

pub(crate) fn number_ok(v: &str) -> bool {
    !v.is_empty()
        && v.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
        && v.parse::<f64>().is_ok_and(f64::is_finite)
}

fn read_worksheet(
    part: &str,
    bytes: &[u8],
    sst: &[String],
    cell_formats: Option<u32>,
    ctx: &mut Ctx<'_>,
) -> Result<RawWorksheet, XlsxError> {
    let limits = ctx.limits;
    let doc = xml::parse_part(part, bytes, &limits.package)?;
    check_root(part, &doc, "worksheet")?;
    let mut out = RawWorksheet {
        rows: Vec::new(),
        cols: Vec::new(),
        merges: Vec::new(),
        dimension: None,
        table_rels: Vec::new(),
        legacy_rel: None,
        breaks: crate::pagebreak::Breaks::default(),
    };
    let mut seen_data = false;
    for c in doc.root_element().children().filter(in_main) {
        match c.tag_name().name() {
            "dimension" => out.dimension = c.attribute("ref").map(str::to_owned),
            "cols" => {
                for col in c.children().filter(in_main) {
                    if col.tag_name().name() != "col" {
                        return Err(XlsxError::unknown(part, "element in cols"));
                    }
                    let min = parse_u32(part, "col min", col.attribute("min").unwrap_or(""))?;
                    let max = parse_u32(part, "col max", col.attribute("max").unwrap_or(""))?;
                    if min == 0 || min > max || max > MAX_COL {
                        return Err(XlsxError::malformed(part, "a column format out of bounds"));
                    }
                    if out.cols.last().is_some_and(|p: &ColSpec| p.max >= min) {
                        return Err(XlsxError::malformed(
                            part,
                            "column formats out of order or overlapping",
                        ));
                    }
                    out.cols.push(ColSpec {
                        min,
                        max,
                        style: style_index(part, col.attribute("style"), cell_formats)?,
                        width: col.attribute("width").map(str::to_owned),
                        hidden: parse_bool(part, "hidden", col.attribute("hidden"))?,
                    });
                }
            }
            "sheetData" => {
                if seen_data {
                    return Err(XlsxError::malformed(part, "two sheetData elements"));
                }
                seen_data = true;
                out.rows = read_rows(part, &c, sst, cell_formats, ctx)?;
            }
            "mergeCells" => {
                for m in c.children().filter(in_main) {
                    if m.tag_name().name() != "mergeCell" {
                        return Err(XlsxError::unknown(part, "element in mergeCells"));
                    }
                    ctx.merges += 1;
                    if ctx.merges > limits.max_merges {
                        return Err(XlsxError::over("merged ranges", limits.max_merges as u64));
                    }
                    let a = m
                        .attribute("ref")
                        .and_then(Area::parse)
                        .ok_or_else(|| XlsxError::malformed(part, "a bad merged range"))?;
                    out.merges.push(a);
                }
            }
            "legacyDrawing" => {
                out.legacy_rel = c.attribute((R, "id")).map(str::to_owned);
            }
            "rowBreaks" | "colBreaks" => {
                let rows = c.tag_name().name() == "rowBreaks";
                for b in c.children().filter(in_main) {
                    let brk = crate::pagebreak::Brk::of(b);
                    match (brk, rows) {
                        (Some(x), true) => out.breaks.rows.push(x),
                        (Some(x), false) => out.breaks.cols.push(x),
                        (None, _) => out.breaks.unreadable = true,
                    }
                }
            }
            "tableParts" => {
                for t in c.children().filter(in_main) {
                    if t.tag_name().name() != "tablePart" {
                        return Err(XlsxError::unknown(part, "element in tableParts"));
                    }
                    let id = t
                        .attribute((R, "id"))
                        .ok_or_else(|| XlsxError::malformed(part, "a tablePart with no r:id"))?;
                    out.table_rels.push(id.to_owned());
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn read_rows(
    part: &str,
    data: &Node<'_, '_>,
    sst: &[String],
    cell_formats: Option<u32>,
    ctx: &mut Ctx<'_>,
) -> Result<Vec<Row>, XlsxError> {
    let limits = ctx.limits;
    let mut rows = Vec::new();
    let mut groups: HashMap<u32, Group> = HashMap::new();
    let mut prev_row = 0u32;
    for row in data.children().filter(|n| n.is_element()) {
        if !is_main(&row, "row") {
            if row.tag_name().name() == "extLst" {
                continue;
            }
            return Err(XlsxError::unknown(part, "element in sheetData"));
        }
        ctx.rows += 1;
        if ctx.rows > limits.max_rows {
            return Err(XlsxError::over("rows", limits.max_rows));
        }
        let index = match row.attribute("r") {
            Some(v) => {
                row_from_digits(v).ok_or_else(|| XlsxError::malformed(part, "a bad row number"))?
            }
            None => prev_row + 1,
        };
        if !(prev_row + 1..=MAX_ROW).contains(&index) {
            return Err(XlsxError::malformed(part, "rows out of order"));
        }
        prev_row = index;
        let mut cells = Vec::new();
        let mut prev_col = 0u32;
        for c in row.children().filter(|n| n.is_element()) {
            if !is_main(&c, "c") {
                if c.tag_name().name() == "extLst" {
                    continue;
                }
                return Err(XlsxError::unknown(part, "element in a row"));
            }
            ctx.cells += 1;
            if ctx.cells > limits.max_cells {
                return Err(XlsxError::over("cells", limits.max_cells));
            }
            let col = match c.attribute("r") {
                Some(v) => {
                    let at = CellRef::parse(v)
                        .ok_or_else(|| XlsxError::malformed(part, "a bad cell reference"))?;
                    if at.row != index {
                        return Err(XlsxError::malformed(part, "a cell outside its row"));
                    }
                    at.col
                }
                None => prev_col + 1,
            };
            if col <= prev_col || col > MAX_COL {
                return Err(XlsxError::malformed(part, "cells out of order"));
            }
            prev_col = col;
            let at = CellRef { row: index, col };
            cells.push(read_cell(
                part,
                &c,
                at,
                sst,
                cell_formats,
                &mut groups,
                limits,
            )?);
        }
        rows.push(Row {
            index,
            key: AxisKey(String::new()),
            style: style_index(part, row.attribute("s"), cell_formats)?,
            height: row.attribute("ht").map(str::to_owned),
            hidden: parse_bool(part, "hidden", row.attribute("hidden"))?,
            range: row.range(),
            cells,
        });
    }
    Ok(rows)
}

fn read_cell(
    part: &str,
    c: &Node<'_, '_>,
    at: CellRef,
    sst: &[String],
    cell_formats: Option<u32>,
    groups: &mut HashMap<u32, Group>,
    limits: &XlsxLimits,
) -> Result<Cell, XlsxError> {
    let mut f = None;
    let mut v = None;
    let mut is = None;
    for k in c.children().filter(|n| n.is_element()) {
        if !in_main(&k) {
            continue;
        }
        match k.tag_name().name() {
            "f" if f.is_none() => f = Some(k),
            "v" if v.is_none() => v = Some(text_of(&k)),
            "is" if is.is_none() => is = Some(k),
            "extLst" => {}
            _ => return Err(XlsxError::unknown(part, "element in a cell")),
        }
    }
    let text_ok = |s: String| -> Result<String, XlsxError> {
        if s.len() > limits.max_string_bytes {
            Err(XlsxError::over(
                "bytes in a string",
                limits.max_string_bytes as u64,
            ))
        } else {
            Ok(s)
        }
    };
    let value = match c.attribute("t").unwrap_or("n") {
        "n" => match v {
            Some(v) if number_ok(&v) => Value::Number(v),
            Some(_) => return Err(XlsxError::malformed(part, "a bad number")),
            None => Value::Empty,
        },
        "s" => match v {
            Some(v) => {
                let i = parse_u32(part, "shared string index", &v)?;
                let text = sst.get(i as usize).ok_or_else(|| {
                    XlsxError::malformed(part, "a shared string index past the table")
                })?;
                Value::Text {
                    text: text.clone(),
                    source: TextSource::Shared(i),
                }
            }
            None => Value::Empty,
        },
        "str" => match v {
            Some(v) => Value::Text {
                text: text_ok(unescape_xstring(&v))?,
                source: TextSource::Formula,
            },
            None => Value::Empty,
        },
        "inlineStr" => match is {
            Some(is) => Value::Text {
                text: text_ok(string_item(&is))?,
                source: TextSource::Inline,
            },
            None => Value::Empty,
        },
        "b" => match v.as_deref() {
            Some("1") | Some("true") => Value::Bool(true),
            Some("0") | Some("false") => Value::Bool(false),
            Some(_) => return Err(XlsxError::malformed(part, "a bad boolean")),
            None => Value::Empty,
        },
        "e" => match v {
            Some(v) if !v.is_empty() => Value::Error(v),
            Some(_) => return Err(XlsxError::malformed(part, "an empty error value")),
            None => Value::Empty,
        },
        "d" => match v {
            Some(v) if !v.is_empty() => Value::Date(v),
            Some(_) => return Err(XlsxError::malformed(part, "an empty date")),
            None => Value::Empty,
        },
        _ => return Err(XlsxError::unknown(part, "cell type")),
    };
    let formula = match f {
        None => None,
        Some(f) => Some(read_formula(part, &f, at, groups, limits)?),
    };
    Ok(Cell {
        col: at.col,
        style: style_index(part, c.attribute("s"), cell_formats)?,
        value,
        formula,
        range: c.range(),
    })
}

fn read_formula(
    part: &str,
    f: &Node<'_, '_>,
    at: CellRef,
    groups: &mut HashMap<u32, Group>,
    limits: &XlsxLimits,
) -> Result<Formula, XlsxError> {
    let text = text_of(f);
    let area = |what: &str| -> Result<Area, XlsxError> {
        f.attribute("ref")
            .and_then(Area::parse)
            .ok_or_else(|| XlsxError::malformed(part, format!("a {what} with a bad ref")))
    };
    match f.attribute("t").unwrap_or("normal") {
        "normal" => {
            let parsed = parse_formula(part, &text, limits)?;
            Ok(Formula::of(FormulaKind::Normal, text, parsed, at))
        }
        "array" => {
            let range = area("array formula")?;
            let parsed = parse_formula(part, &text, limits)?;
            Ok(Formula::of(FormulaKind::Array { range }, text, parsed, at))
        }
        "dataTable" => {
            let parsed = parse_formula(part, &text, limits)?;
            Ok(Formula::of(FormulaKind::DataTable, text, parsed, at))
        }
        "shared" => {
            let si = parse_u32(
                part,
                "shared formula index",
                f.attribute("si").unwrap_or(""),
            )?;
            if f.attribute("ref").is_some() && !text.is_empty() {
                // the group's first cell
                if groups.contains_key(&si) {
                    return Err(XlsxError::malformed(
                        part,
                        "a shared formula group starts twice",
                    ));
                }
                let range = area("shared formula")?;
                let parsed = parse_formula(part, &text, limits)?;
                groups.insert(
                    si,
                    Group {
                        at,
                        text: text.clone(),
                        parsed: parsed.clone(),
                    },
                );
                return Ok(Formula::of(
                    FormulaKind::Shared {
                        si,
                        master: true,
                        range: Some(range),
                    },
                    text,
                    parsed,
                    at,
                ));
            }
            // a member: the group's text, shifted here (its own text, if any, is ignored)
            let g = groups.get(&si).ok_or_else(|| {
                XlsxError::malformed(
                    part,
                    "a shared formula member before its group's first cell",
                )
            })?;
            let drow = i64::from(at.row) - i64::from(g.at.row);
            let dcol = i64::from(at.col) - i64::from(g.at.col);
            let text = formula::shifted(&g.text, &g.parsed, drow, dcol);
            let parsed = parse_formula(part, &text, limits)?;
            Ok(Formula::of(
                FormulaKind::Shared {
                    si,
                    master: false,
                    range: None,
                },
                text,
                parsed,
                at,
            ))
        }
        _ => Err(XlsxError::unknown(part, "formula type")),
    }
}

// ----- tables -----

fn read_table(
    part: &str,
    bytes: &[u8],
    sheet: usize,
    lim: &k2_mpc_opc::Limits,
) -> Result<Table, XlsxError> {
    let doc = xml::parse_part(part, bytes, lim)?;
    check_root(part, &doc, "table")?;
    let t = doc.root_element();
    let id = parse_u32(part, "table id", t.attribute("id").unwrap_or(""))?;
    let area = t
        .attribute("ref")
        .and_then(Area::parse)
        .ok_or_else(|| XlsxError::malformed(part, "a table with a bad ref"))?;
    let count = |name: &str, default: u32| -> Result<u32, XlsxError> {
        match t.attribute(name) {
            None => Ok(default),
            Some(v) => parse_u32(part, name, v),
        }
    };
    let header_rows = count("headerRowCount", 1)?;
    let totals_rows = count("totalsRowCount", 0)?;
    let mut columns = Vec::new();
    let mut ids = BTreeSet::new();
    if let Some(tc) = t.children().find(|c| is_main(c, "tableColumns")) {
        for c in tc.children().filter(in_main) {
            if c.tag_name().name() != "tableColumn" {
                return Err(XlsxError::unknown(part, "element in tableColumns"));
            }
            let cid = parse_u32(part, "table column id", c.attribute("id").unwrap_or(""))?;
            if !ids.insert(cid) {
                return Err(XlsxError::malformed(part, "a table column ID repeats"));
            }
            columns.push(TableColumn {
                id: cid,
                name: unescape_xstring(c.attribute("name").unwrap_or("")),
            });
        }
    }
    if columns.len() as u32 != area.width() {
        return Err(XlsxError::malformed(
            part,
            "a table's columns don't match its range",
        ));
    }
    Ok(Table {
        id,
        name: t.attribute("name").unwrap_or("").to_owned(),
        display_name: t.attribute("displayName").unwrap_or("").to_owned(),
        sheet,
        area,
        columns,
        header_rows,
        totals_rows,
        part: part.to_owned(),
    })
}

// ----- keys -----

/// Mint every sheet's row and column keys ([`crate::keys`]: what gets a key), and give each
/// row its key.
fn assign_keys(wb: &mut Workbook) {
    let n = wb.sheets.len();
    let mut rows: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut cols: Vec<Vec<u32>> = vec![Vec::new(); n];
    let mut corner = |s: usize, e: &crate::formula::Endpoint| {
        if let Some(r) = e.row {
            rows[s].push(r.index);
        }
        if let Some(c) = e.col {
            cols[s].push(c.index);
        }
    };
    for (i, s) in wb.sheets.iter().enumerate() {
        for r in &s.rows {
            for c in &r.cells {
                if let Some(f) = &c.formula {
                    for x in &f.refs {
                        if let Some(t) = wb.target_sheet(x, Some(i)) {
                            corner(t, &x.first);
                            corner(t, &x.last);
                        }
                    }
                }
            }
        }
    }
    for d in &wb.names {
        for x in &d.refs {
            if let Some(t) = wb.target_sheet(x, d.scope) {
                corner(t, &x.first);
                corner(t, &x.last);
            }
        }
    }
    for (i, s) in wb.sheets.iter().enumerate() {
        for r in &s.rows {
            rows[i].push(r.index);
            cols[i].extend(r.cells.iter().map(|c| c.col));
        }
        for c in &s.cols {
            cols[i].push(c.min);
            cols[i].push(c.max);
        }
        for a in s.drawing.iter().flat_map(|d| &d.anchors) {
            rows[i].extend([a.from.row, a.to.row]);
            cols[i].extend([a.from.col, a.to.col]);
        }
        for (_, a) in s.notes.iter().flat_map(|n| &n.controls) {
            if let Some(a) = a {
                rows[i].extend([a.from.row, a.to.row]);
                cols[i].extend([a.from.col, a.to.col]);
            }
        }
        for n in s.notes.iter().flat_map(|n| &n.notes) {
            rows[i].push(n.cell.row);
            cols[i].push(n.cell.col);
            if let Some(a) = &n.shape {
                rows[i].extend([a.from.row, a.to.row]);
                cols[i].extend([a.from.col, a.to.col]);
            }
        }
        for b in &s.breaks.rows {
            rows[i].extend(b.sides(crate::addr::MAX_ROW));
        }
        for b in &s.breaks.cols {
            cols[i].extend(b.sides(crate::addr::MAX_COL));
        }
        let areas = s
            .merges
            .iter()
            .chain(s.tables.iter().map(|&t| &wb.tables[t].area));
        for a in areas {
            rows[i].push(a.first.row);
            rows[i].push(a.last.row);
            cols[i].push(a.first.col);
            cols[i].push(a.last.col);
        }
    }
    for (i, s) in wb.sheets.iter_mut().enumerate() {
        s.row_axis = Axis::mint('r', std::mem::take(&mut rows[i]));
        s.col_axis = Axis::mint('c', std::mem::take(&mut cols[i]));
        for r in &mut s.rows {
            if let Some(k) = s.row_axis.key_at(r.index) {
                r.key = k.clone();
            }
        }
    }
}

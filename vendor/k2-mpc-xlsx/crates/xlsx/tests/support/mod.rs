//! Our own generated workbooks, the default fixtures: a small builder that writes every part
//! as text, and a zip writer that shares no code with the package layer. A test states the
//! XML it means, so the expected model is known.
#![allow(dead_code)]

use std::io::Write;

use flate2::write::DeflateEncoder;
use flate2::Compression;

pub const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
pub const CT_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
pub const CT_WS: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
pub const CT_CS: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml";

// ----- zip -----

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn p16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn p32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// A zip of `(name, content)` entries in order: deflated (level 6) or stored.
pub fn zip(entries: &[(String, Vec<u8>)], deflate: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for (name, content) in entries {
        let (method, data) = if deflate {
            let mut w = DeflateEncoder::new(Vec::new(), Compression::new(6));
            w.write_all(content).unwrap();
            (8u16, w.finish().unwrap())
        } else {
            (0u16, content.clone())
        };
        let crc = crc32(content);
        let at = out.len() as u32;
        p32(&mut out, 0x0403_4B50);
        p16(&mut out, 20);
        p16(&mut out, 0);
        p16(&mut out, method);
        p16(&mut out, 0x6000);
        p16(&mut out, 0x5A21);
        p32(&mut out, crc);
        p32(&mut out, data.len() as u32);
        p32(&mut out, content.len() as u32);
        p16(&mut out, name.len() as u16);
        p16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&data);
        p32(&mut cd, 0x0201_4B50);
        p16(&mut cd, 20);
        p16(&mut cd, 20);
        p16(&mut cd, 0);
        p16(&mut cd, method);
        p16(&mut cd, 0x6000);
        p16(&mut cd, 0x5A21);
        p32(&mut cd, crc);
        p32(&mut cd, data.len() as u32);
        p32(&mut cd, content.len() as u32);
        p16(&mut cd, name.len() as u16);
        p16(&mut cd, 0);
        p16(&mut cd, 0);
        p16(&mut cd, 0);
        p16(&mut cd, 0);
        p32(&mut cd, 0);
        p32(&mut cd, at);
        cd.extend_from_slice(name.as_bytes());
    }
    let cd_at = out.len() as u32;
    out.extend_from_slice(&cd);
    p32(&mut out, 0x0605_4B50);
    p16(&mut out, 0);
    p16(&mut out, 0);
    p16(&mut out, entries.len() as u16);
    p16(&mut out, entries.len() as u16);
    p32(&mut out, cd.len() as u32);
    p32(&mut out, cd_at);
    p16(&mut out, 0);
    out
}

// ----- XML -----

/// Text escaped for XML content and attributes.
pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A shared string item holding plain text.
pub fn si(text: &str) -> String {
    format!("<si><t xml:space=\"preserve\">{}</t></si>", esc(text))
}

/// A number cell.
pub fn num(r: &str, v: &str) -> String {
    format!("<c r=\"{r}\"><v>{v}</v></c>")
}

/// A shared string cell.
pub fn sst(r: &str, i: usize) -> String {
    format!("<c r=\"{r}\" t=\"s\"><v>{i}</v></c>")
}

/// An inline string cell.
pub fn inline(r: &str, text: &str) -> String {
    format!(
        "<c r=\"{r}\" t=\"inlineStr\"><is><t>{}</t></is></c>",
        esc(text)
    )
}

/// A formula cell with a cached number.
pub fn fcell(r: &str, f: &str, v: &str) -> String {
    format!("<c r=\"{r}\"><f>{}</f><v>{v}</v></c>", esc(f))
}

/// A row element.
pub fn row(r: u32, cells: &[String]) -> String {
    format!("<row r=\"{r}\">{}</row>", cells.concat())
}

// ----- a workbook -----

/// What kind of sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Work,
    Chart,
}

/// One sheet: its `sheets/sheet` attributes and the part's body.
#[derive(Debug, Clone)]
pub struct SheetSpec {
    pub name: String,
    pub id: u32,
    /// `state`, written when set.
    pub state: Option<String>,
    pub kind: Kind,
    /// Elements before `sheetData` (`dimension`, `cols`...).
    pub before: String,
    /// `sheetData`'s content.
    pub data: String,
    /// Elements after `sheetData` (`mergeCells`...), before `tableParts`.
    pub after: String,
    /// Each table part's whole XML.
    pub tables: Vec<String>,
    /// The part's content type (default: by kind).
    pub ct: Option<String>,
}

impl SheetSpec {
    pub fn new(name: &str, id: u32, data: &str) -> SheetSpec {
        SheetSpec {
            name: name.to_owned(),
            id,
            state: None,
            kind: Kind::Work,
            before: String::new(),
            data: data.to_owned(),
            after: String::new(),
            tables: Vec::new(),
            ct: None,
        }
    }

    pub fn chart(name: &str, id: u32) -> SheetSpec {
        SheetSpec {
            kind: Kind::Chart,
            ..SheetSpec::new(name, id, "")
        }
    }
}

/// A workbook to generate.
#[derive(Debug, Clone)]
pub struct Book {
    pub sheets: Vec<SheetSpec>,
    /// Raw `definedName` elements.
    pub names: Vec<String>,
    /// Raw `si` elements; no shared strings part when `None`.
    pub sst: Option<Vec<String>>,
    /// The number of cell formats; no styles part when `None`.
    pub styles: Option<usize>,
    pub date1904: bool,
    /// The workbook part's content type.
    pub main_ct: String,
    /// The officeDocument relationship's type.
    pub office_rel: String,
    /// The workbook part's namespace.
    pub ns: String,
    /// Extra parts: (name, content type override, content).
    pub extra: Vec<(String, Option<String>, Vec<u8>)>,
    pub deflate: bool,
    /// Write a calculation chain part (`xl/calcChain.xml`) with its relationship.
    pub calc_chain: bool,
}

impl Book {
    pub fn new(sheets: Vec<SheetSpec>) -> Book {
        Book {
            sheets,
            names: Vec::new(),
            sst: None,
            styles: Some(4),
            date1904: false,
            main_ct: CT_MAIN.to_owned(),
            office_rel: format!("{REL}officeDocument"),
            ns: MAIN.to_owned(),
            extra: Vec::new(),
            deflate: true,
            calc_chain: false,
        }
    }

    /// A workbook with one sheet `Sheet1` (id 1) holding `data`.
    pub fn one(data: &str) -> Book {
        Book::new(vec![SheetSpec::new("Sheet1", 1, data)])
    }

    pub fn with_sst(mut self, items: &[&str]) -> Book {
        self.sst = Some(items.iter().map(|s| si(s)).collect());
        self
    }

    /// The parts, in zip order.
    pub fn parts(&self) -> Vec<(String, Vec<u8>)> {
        let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
        let mut overrides = vec![("/xl/workbook.xml".to_owned(), self.main_ct.clone())];
        let mut wb_rels = String::new();
        let mut sheets_xml = String::new();
        let mut sheet_parts = Vec::new();
        let mut table_n = 0;
        for (i, s) in self.sheets.iter().enumerate() {
            let n = i + 1;
            let (dir, root, ct, rel) = match s.kind {
                Kind::Work => ("worksheets", "worksheet", CT_WS, "worksheet"),
                Kind::Chart => ("chartsheets", "chartsheet", CT_CS, "chartsheet"),
            };
            let pname = format!("xl/{dir}/sheet{n}.xml");
            overrides.push((format!("/{pname}"), s.ct.clone().unwrap_or(ct.to_owned())));
            wb_rels.push_str(&format!(
                "<Relationship Id=\"rId{n}\" Type=\"{REL}{rel}\" Target=\"{dir}/sheet{n}.xml\"/>"
            ));
            let state = s
                .state
                .as_ref()
                .map(|v| format!(" state=\"{v}\""))
                .unwrap_or_default();
            sheets_xml.push_str(&format!(
                "<sheet name=\"{}\" sheetId=\"{}\"{state} r:id=\"rId{n}\"/>",
                esc(&s.name),
                s.id
            ));
            let body = match s.kind {
                Kind::Work => {
                    let mut tparts = String::new();
                    let mut srels = String::new();
                    for (k, t) in s.tables.iter().enumerate() {
                        table_n += 1;
                        let tname = format!("xl/tables/table{table_n}.xml");
                        overrides.push((
                            format!("/{tname}"),
                            "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"
                                .to_owned(),
                        ));
                        tparts.push_str(&format!("<tablePart r:id=\"rId{}\"/>", k + 1));
                        srels.push_str(&format!(
                            "<Relationship Id=\"rId{}\" Type=\"{REL}table\" Target=\"../tables/table{table_n}.xml\"/>",
                            k + 1
                        ));
                        sheet_parts.push((tname, t.as_bytes().to_vec()));
                    }
                    if !srels.is_empty() {
                        sheet_parts.push((
                            format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
                            rels_xml(&srels).into_bytes(),
                        ));
                        tparts = format!(
                            "<tableParts count=\"{}\">{tparts}</tableParts>",
                            s.tables.len()
                        );
                    }
                    format!(
                        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<{root} xmlns=\"{MAIN}\" xmlns:r=\"{R}\">{}<sheetData>{}</sheetData>{}{tparts}</{root}>",
                        s.before, s.data, s.after
                    )
                }
                Kind::Chart => format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<{root} xmlns=\"{MAIN}\" xmlns:r=\"{R}\"><sheetViews/></{root}>"
                ),
            };
            sheet_parts.insert(0, (pname, body.into_bytes()));
        }
        let mut next = self.sheets.len() + 1;
        if self.calc_chain {
            overrides.push((
                "/xl/calcChain.xml".to_owned(),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"
                    .to_owned(),
            ));
            wb_rels.push_str(&format!(
                "<Relationship Id=\"rId{next}\" Type=\"{REL}calcChain\" Target=\"calcChain.xml\"/>"
            ));
            next += 1;
            parts.push((
                "xl/calcChain.xml".to_owned(),
                format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<calcChain xmlns=\"{MAIN}\"><c r=\"A1\" i=\"1\"/></calcChain>").into_bytes(),
            ));
        }
        if let Some(items) = &self.sst {
            overrides.push((
                "/xl/sharedStrings.xml".to_owned(),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"
                    .to_owned(),
            ));
            wb_rels.push_str(&format!(
                "<Relationship Id=\"rId{next}\" Type=\"{REL}sharedStrings\" Target=\"sharedStrings.xml\"/>"
            ));
            next += 1;
            parts.push((
                "xl/sharedStrings.xml".to_owned(),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<sst xmlns=\"{MAIN}\" count=\"{n}\" uniqueCount=\"{n}\">{}</sst>",
                    items.concat(),
                    n = items.len()
                )
                .into_bytes(),
            ));
        }
        if let Some(n) = self.styles {
            overrides.push((
                "/xl/styles.xml".to_owned(),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml".to_owned(),
            ));
            wb_rels.push_str(&format!(
                "<Relationship Id=\"rId{next}\" Type=\"{REL}styles\" Target=\"styles.xml\"/>"
            ));
            parts.push((
                "xl/styles.xml".to_owned(),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<styleSheet xmlns=\"{MAIN}\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"{n}\">{}</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>",
                    "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>".repeat(n)
                )
                .into_bytes(),
            ));
        }
        for (name, ct, _) in &self.extra {
            if let Some(ct) = ct {
                overrides.push((format!("/{name}"), ct.clone()));
            }
        }
        let date = if self.date1904 {
            "<workbookPr date1904=\"1\"/>"
        } else {
            "<workbookPr/>"
        };
        let names = if self.names.is_empty() {
            String::new()
        } else {
            format!("<definedNames>{}</definedNames>", self.names.concat())
        };
        let workbook = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"{}\" xmlns:r=\"{R}\">{date}<bookViews><workbookView/></bookViews><sheets>{sheets_xml}</sheets>{names}<calcPr calcId=\"0\"/></workbook>",
            self.ns
        );
        let mut ct = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"bin\" ContentType=\"application/octet-stream\"/>",
        );
        for (p, t) in &overrides {
            ct.push_str(&format!("<Override PartName=\"{p}\" ContentType=\"{t}\"/>"));
        }
        ct.push_str("</Types>");
        let mut out = vec![
            ("[Content_Types].xml".to_owned(), ct.into_bytes()),
            (
                "_rels/.rels".to_owned(),
                rels_xml(&format!(
                    "<Relationship Id=\"rId1\" Type=\"{}\" Target=\"xl/workbook.xml\"/>",
                    self.office_rel
                ))
                .into_bytes(),
            ),
            ("xl/workbook.xml".to_owned(), workbook.into_bytes()),
            (
                "xl/_rels/workbook.xml.rels".to_owned(),
                rels_xml(&wb_rels).into_bytes(),
            ),
        ];
        out.extend(sheet_parts);
        out.extend(parts);
        for (name, _, content) in &self.extra {
            out.push((name.clone(), content.clone()));
        }
        out
    }

    /// The file.
    pub fn bytes(&self) -> Vec<u8> {
        zip(&self.parts(), self.deflate)
    }
}

pub fn rels_xml(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{body}</Relationships>"
    )
}

/// A table part: `id`, `name`, `ref`, its columns' names.
pub fn table_xml(id: u32, name: &str, area: &str, cols: &[&str]) -> String {
    let mut c = String::new();
    for (i, n) in cols.iter().enumerate() {
        c.push_str(&format!(
            "<tableColumn id=\"{}\" name=\"{}\"/>",
            i + 1,
            esc(n)
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<table xmlns=\"{MAIN}\" id=\"{id}\" name=\"{name}\" displayName=\"{name}\" ref=\"{area}\" totalsRowShown=\"0\"><autoFilter ref=\"{area}\"/><tableColumns count=\"{}\">{c}</tableColumns><tableStyleInfo name=\"TableStyleMedium2\" showFirstColumn=\"0\" showLastColumn=\"0\" showRowStripes=\"1\" showColumnStripes=\"0\"/></table>",
        cols.len()
    )
}

/// A tiny deterministic generator (xorshift), so fixtures are the same on every machine.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    pub fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

pub mod empty_rows;
pub mod live;
pub mod live_rows;
pub mod matrix;
pub mod shift2_rows;
pub mod shift_rows;
pub mod splice_rows;

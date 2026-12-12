//! An empty deck to start from: [`empty_deck`] writes a `.pptx` with one blank slide, on one
//! master with one layout (`Blank`) and a theme, at the slide size asked for. It holds no text,
//! no shapes, no document properties and nothing that names a person, a time or a machine.
//!
//! The package is written by the shared package layer's zip writer (`k2_mpc_opc::zip::write`,
//! every entry new: deflated, with a fixed time), so the same size gives the same bytes. It
//! reads back through this pack's own reader ([`crate::Pptx::open`]) as one slide.

use k2_mpc_opc::zip::{self, Package, Source};

use crate::mutant;
use crate::{Decline, Limits};

/// A slide size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlideSize {
    /// 16:9, 13.333 by 7.5 inches (12192000 by 6858000 EMU): what presentation apps start with.
    Wide,
    /// 4:3, 10 by 7.5 inches (9144000 by 6858000 EMU).
    Standard,
}

impl SlideSize {
    /// The size's word, as [`crate::hooks::empty_doc`]'s `size` option takes it.
    pub fn word(self) -> &'static str {
        match self {
            SlideSize::Wide => "16:9",
            SlideSize::Standard => "4:3",
        }
    }

    /// The size from its word (`16:9` or `4:3`).
    pub fn from_word(w: &str) -> Option<SlideSize> {
        match w.trim() {
            "16:9" => Some(SlideSize::Wide),
            "4:3" => Some(SlideSize::Standard),
            _ => None,
        }
    }

    /// Width and height in EMU.
    pub fn emu(self) -> (i64, i64) {
        match self {
            SlideSize::Wide => (12_192_000, 6_858_000),
            SlideSize::Standard => (9_144_000, 6_858_000),
        }
    }
}

/// The slide's id (`sldId`): the lowest the format allows.
pub const SLIDE_ID: u32 = 256;
/// The master's id; the layout's is one more.
pub const MASTER_ID: u64 = 2_147_483_648;
/// The layout's id.
pub const LAYOUT_ID: u64 = 2_147_483_649;
/// The layout's name.
pub const LAYOUT_NAME: &str = "Blank";

const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RT: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.";
const CT_THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

/// An empty shape tree: its group's properties only.
const GRP: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

const CLR_MAP: &str = "bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"";

fn ns() -> String {
    format!("xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:p=\"{P}\"")
}

fn rels(list: &[(&str, &str, &str)]) -> String {
    let items: String = list
        .iter()
        .map(|(id, ty, t)| format!("<Relationship Id=\"{id}\" Type=\"{RT}{ty}\" Target=\"{t}\"/>"))
        .collect();
    format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{items}</Relationships>")
}

fn presentation(size: SlideSize) -> String {
    let (cx, cy) = size.emu();
    let kind = match size {
        SlideSize::Wide => "",
        SlideSize::Standard => " type=\"screen4x3\"",
    };
    let slides = if mutant::active("EmptyDeckNoSlide") {
        String::new()
    } else {
        format!("<p:sldIdLst><p:sldId id=\"{SLIDE_ID}\" r:id=\"rId2\"/></p:sldIdLst>")
    };
    format!(
        "{HEAD}<p:presentation {} saveSubsetFonts=\"1\"><p:sldMasterIdLst><p:sldMasterId id=\"{MASTER_ID}\" r:id=\"rId1\"/></p:sldMasterIdLst>{slides}<p:sldSz cx=\"{cx}\" cy=\"{cy}\"{kind}/><p:notesSz cx=\"6858000\" cy=\"9144000\"/><p:defaultTextStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr></p:defaultTextStyle></p:presentation>",
        ns()
    )
}

fn slide() -> String {
    format!(
        "{HEAD}<p:sld {}><p:cSld><p:spTree>{GRP}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>",
        ns()
    )
}

fn master() -> String {
    format!(
        "{HEAD}<p:sldMaster {}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree>{GRP}</p:spTree></p:cSld><p:clrMap {CLR_MAP}/><p:sldLayoutIdLst><p:sldLayoutId id=\"{LAYOUT_ID}\" r:id=\"rId1\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz=\"4400\"/></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr><a:defRPr sz=\"2800\"/></a:lvl1pPr></p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr></p:otherStyle></p:txStyles></p:sldMaster>",
        ns()
    )
}

fn layout() -> String {
    format!(
        "{HEAD}<p:sldLayout {} type=\"blank\" preserve=\"1\"><p:cSld name=\"{LAYOUT_NAME}\"><p:spTree>{GRP}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>",
        ns()
    )
}

fn theme() -> String {
    let c = |n: &str, v: &str| format!("<a:{n}><a:srgbClr val=\"{v}\"/></a:{n}>");
    let fill = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let ln = "<a:ln w=\"6350\"><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln>";
    let eff = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    let font = "<a:latin typeface=\"Arial\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/>";
    format!(
        "{HEAD}<a:theme xmlns:a=\"{A}\" name=\"Blank\"><a:themeElements><a:clrScheme name=\"Blank\">{}{}{}{}{}{}{}{}{}{}{}{}</a:clrScheme><a:fontScheme name=\"Blank\"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name=\"Blank\"><a:fillStyleLst>{fill}{fill}{fill}</a:fillStyleLst><a:lnStyleLst>{ln}{ln}{ln}</a:lnStyleLst><a:effectStyleLst>{eff}{eff}{eff}</a:effectStyleLst><a:bgFillStyleLst>{fill}{fill}{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>",
        c("dk1", "000000"),
        c("lt1", "FFFFFF"),
        c("dk2", "44546A"),
        c("lt2", "E7E6E6"),
        c("accent1", "4472C4"),
        c("accent2", "ED7D31"),
        c("accent3", "A5A5A5"),
        c("accent4", "FFC000"),
        c("accent5", "5B9BD5"),
        c("accent6", "70AD47"),
        c("hlink", "0563C1"),
        c("folHlink", "954F72"),
    )
}

/// Every part of the empty deck, in the order they are written: the content types first.
pub fn parts(size: SlideSize) -> Vec<(String, Vec<u8>)> {
    let types: String = [
        (
            "/ppt/presentation.xml",
            format!("{CT}presentation.main+xml"),
        ),
        ("/ppt/slides/slide1.xml", format!("{CT}slide+xml")),
        (
            "/ppt/slideMasters/slideMaster1.xml",
            format!("{CT}slideMaster+xml"),
        ),
        (
            "/ppt/slideLayouts/slideLayout1.xml",
            format!("{CT}slideLayout+xml"),
        ),
        ("/ppt/theme/theme1.xml", CT_THEME.to_owned()),
        ("/ppt/presProps.xml", format!("{CT}presProps+xml")),
        ("/ppt/viewProps.xml", format!("{CT}viewProps+xml")),
        ("/ppt/tableStyles.xml", format!("{CT}tableStyles+xml")),
    ]
    .iter()
    .map(|(p, t)| format!("<Override PartName=\"{p}\" ContentType=\"{t}\"/>"))
    .collect();
    let content_types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>{types}</Types>"
    );
    let slide_rels = if mutant::active("EmptyDeckNoLayoutRel") {
        rels(&[])
    } else {
        rels(&[("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")])
    };
    let out: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", content_types),
        (
            "_rels/.rels",
            rels(&[("rId1", "officeDocument", "ppt/presentation.xml")]),
        ),
        ("ppt/presentation.xml", presentation(size)),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&[
                ("rId1", "slideMaster", "slideMasters/slideMaster1.xml"),
                ("rId2", "slide", "slides/slide1.xml"),
                ("rId3", "theme", "theme/theme1.xml"),
                ("rId4", "presProps", "presProps.xml"),
                ("rId5", "viewProps", "viewProps.xml"),
                ("rId6", "tableStyles", "tableStyles.xml"),
            ]),
        ),
        ("ppt/slides/slide1.xml", slide()),
        ("ppt/slides/_rels/slide1.xml.rels", slide_rels),
        ("ppt/slideMasters/slideMaster1.xml", master()),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            rels(&[
                ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("rId2", "theme", "../theme/theme1.xml"),
            ]),
        ),
        ("ppt/slideLayouts/slideLayout1.xml", layout()),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            rels(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
        ("ppt/theme/theme1.xml", theme()),
        (
            "ppt/presProps.xml",
            format!("{HEAD}<p:presentationPr {}/>", ns()),
        ),
        ("ppt/viewProps.xml", format!("{HEAD}<p:viewPr {}/>", ns())),
        (
            "ppt/tableStyles.xml",
            format!("{HEAD}<a:tblStyleLst xmlns:a=\"{A}\" def=\"{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}\"/>"),
        ),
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

/// The empty deck's bytes: [`parts`] written by the package layer as new entries.
pub fn empty_deck(size: SlideSize) -> Result<Vec<u8>, Decline> {
    let template = Package::read(&EMPTY_ZIP, &Limits::default())?;
    let parts = parts(size);
    let items: Vec<Source<'_, '_>> = parts
        .iter()
        .map(|(n, c)| Source::New(n.as_str(), c.as_slice()))
        .collect();
    zip::write(&template, &items)
}

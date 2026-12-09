//! An empty drawing to start from: [`empty_doc`] writes a DXF 2018 (`AC1032`) file with the
//! units and starting layers asked for, and nothing drawn. A pure function: no clock, no
//! randomness, no I/O, so the same options give the same bytes.
//!
//! What it holds: the header (`$ACADVER`, `$DWGCODEPAGE`, `$INSUNITS`, `$MEASUREMENT`,
//! `$CLAYER` (layer `0`), `$CELTYPE`, `$CECOLOR`, `$TEXTSTYLE`, `$DIMSTYLE`, `$HANDSEED`); the
//! tables (one active viewport; linetypes `ByBlock`, `ByLayer`, `Continuous` and `DASHED`; layer
//! `0` and the layers asked for; text style `Standard`; the application `ACAD`; dimension style
//! `Standard`; the records of model and paper space); the blocks of model and paper space; no
//! entities; and the objects every drawing from 2000 on holds (the root dictionary and its
//! group, layout, multiline style, plot settings and plot style name dictionaries, the default
//! plot style, the standard multiline style, and the `Model` and `Layout1` layouts). Every
//! table, record, block and object has a handle, and `$HANDSEED` is above them all.
//!
//! The edit verbs then draw on it as on any drawing (`entity add`, `layer add`, …).

use k2_mpc_cad_model::args::{self, Spec};
use k2_mpc_cad_model::model::Units;

use crate::edit::layer::name_rules;
use crate::error::{CadError, NAME_TAKEN, TABLE_ENTRY_MISSING, USAGE};

/// A starting layer: its name, colour (1 to 255) and linetype (`Continuous` or `DASHED`, any
/// case).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLayer {
    pub name: String,
    pub color: i64,
    pub ltype: String,
}

impl NewLayer {
    /// Layer `name` in `color`, its linetype `Continuous`.
    pub fn new(name: &str, color: i64) -> NewLayer {
        NewLayer {
            name: name.to_owned(),
            color,
            ltype: "Continuous".to_owned(),
        }
    }
}

/// What [`empty_doc`] writes: the drawing's units (a unit word as `drawing info` gives it:
/// `mm`, `cm`, `m`, `in`, `ft`, …, or `unitless`) and its layers beside `0`, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyDoc {
    pub units: String,
    pub layers: Vec<NewLayer>,
}

impl EmptyDoc {
    /// A drawing in `units` with layer `0` alone.
    pub fn new(units: &str) -> EmptyDoc {
        EmptyDoc {
            units: units.to_owned(),
            layers: Vec::new(),
        }
    }

    /// The same, with layer `l` after those before it.
    pub fn layer(mut self, l: NewLayer) -> EmptyDoc {
        self.layers.push(l);
        self
    }
}

/// The units whose measurement system is metric (`$MEASUREMENT` 1); every other is 0.
const METRIC: [&str; 11] = [
    "mm", "cm", "m", "km", "um", "nm", "dm", "dam", "hm", "gm", "angstrom",
];

/// The linetypes the drawing holds, as its table spells them.
const LTYPES: [&str; 4] = ["ByBlock", "ByLayer", "Continuous", "DASHED"];

// The handles, fixed: the same options give the same bytes.
const H_VPORT_T: u64 = 0x10;
const H_VPORT: u64 = 0x11;
const H_LTYPE_T: u64 = 0x12;
/// The four linetypes', from this one up.
const H_LTYPE: u64 = 0x13;
const H_LAYER_T: u64 = 0x17;
const H_LAYER0: u64 = 0x18;
const H_STYLE_T: u64 = 0x19;
const H_STYLE: u64 = 0x1A;
const H_VIEW_T: u64 = 0x1B;
const H_UCS_T: u64 = 0x1C;
const H_APPID_T: u64 = 0x1D;
const H_APPID: u64 = 0x1E;
const H_DIMSTYLE_T: u64 = 0x1F;
const H_DIMSTYLE: u64 = 0x20;
const H_BR_T: u64 = 0x21;
const H_BR_MODEL: u64 = 0x22;
const H_BR_PAPER: u64 = 0x23;
const H_BLOCK_MODEL: u64 = 0x24;
const H_ENDBLK_MODEL: u64 = 0x25;
const H_BLOCK_PAPER: u64 = 0x26;
const H_ENDBLK_PAPER: u64 = 0x27;
const H_ROOT: u64 = 0x28;
const H_GROUPS: u64 = 0x29;
const H_LAYOUTS: u64 = 0x2A;
const H_MLINES: u64 = 0x2B;
const H_PLOTSET: u64 = 0x2C;
const H_PLOTSTYLES: u64 = 0x2D;
const H_PLACEHOLDER: u64 = 0x2E;
const H_MLINESTYLE: u64 = 0x2F;
const H_LAYOUT_MODEL: u64 = 0x30;
const H_LAYOUT_PAPER: u64 = 0x31;
/// The layers asked for, from this one up.
const H_LAYERS: u64 = 0x32;

/// The most starting layers (each one more record; a drawing grows past this through
/// `layer add`).
pub const LAYERS_MAX: usize = 4096;

struct W(Vec<u8>);

impl W {
    fn p(&mut self, code: i32, v: &str) {
        self.0
            .extend_from_slice(format!("{code:>3}\r\n{v}\r\n").as_bytes());
    }
    fn h(&mut self, code: i32, h: u64) {
        self.p(code, &format!("{h:X}"));
    }
    fn all(&mut self, pairs: &[(i32, &str)]) {
        for (c, v) in pairs {
            self.p(*c, v);
        }
    }
    /// A table's head: its name, handle and entry count.
    fn table(&mut self, name: &str, h: u64, count: usize) {
        self.p(0, "TABLE");
        self.p(2, name);
        self.h(5, h);
        self.p(330, "0");
        self.p(100, "AcDbSymbolTable");
        self.p(70, &count.to_string());
    }
    /// A table entry's head: its kind, handle, owner (its table) and class.
    fn entry(&mut self, kind: &str, h: u64, table: u64, sub: &str) {
        self.p(0, kind);
        self.h(5, h);
        self.h(330, table);
        self.p(100, "AcDbSymbolTableRecord");
        self.p(100, sub);
    }
    /// An object's head with its reactor (its owner).
    fn object(&mut self, kind: &str, h: u64, owner: u64) {
        self.p(0, kind);
        self.h(5, h);
        self.p(102, "{ACAD_REACTORS");
        self.h(330, owner);
        self.p(102, "}");
        self.h(330, owner);
    }
}

/// A unit code by its word (`drawing info`'s): `None` for a word no code has.
fn unit_code(word: &str) -> Option<i64> {
    (0..=24).find(|&c| {
        Units::from_codes(Some(c), None)
            .word
            .eq_ignore_ascii_case(word)
    })
}

/// An empty drawing with `opts`' units and layers (module docs). Refuses, never guesses: a unit
/// word no code has (`CAD-E004`), a layer name the format doesn't allow (`DXF-E035`) or one
/// already given or `0` (`DXF-E030`), a colour outside 1 to 255 (`CAD-E004`), a linetype the
/// drawing doesn't hold (`DXF-E053`).
pub fn empty_doc(opts: &EmptyDoc) -> Result<Vec<u8>, CadError> {
    let units = unit_code(&opts.units).ok_or_else(|| {
        CadError::new(
            USAGE,
            format!("{:?} isn't a unit word", opts.units),
            "give mm, cm, m, km, in, ft, yd, mi or another unit word `drawing info` gives, or unitless",
        )
    })?;
    if opts.layers.len() > LAYERS_MAX {
        return Err(CadError::new(
            USAGE,
            format!("{} starting layers, over {LAYERS_MAX}", opts.layers.len()),
            "start with fewer layers and add the rest with `layer add`",
        ));
    }
    let mut layers: Vec<(String, i64, &'static str)> = Vec::with_capacity(opts.layers.len());
    for l in &opts.layers {
        name_rules(&l.name, l.name.len())?;
        let taken = l.name == "0"
            || layers
                .iter()
                .any(|(n, _, _)| n.eq_ignore_ascii_case(&l.name));
        if taken {
            return Err(CadError::new(
                NAME_TAKEN,
                format!(
                    "layer {:?} is given twice (or is 0, which every drawing has)",
                    l.name
                ),
                "give each starting layer once, and none named 0",
            ));
        }
        if !(1..=255).contains(&l.color) {
            return Err(CadError::new(
                USAGE,
                format!("layer {:?}'s colour {} isn't 1 to 255", l.name, l.color),
                "give a colour number from 1 to 255",
            ));
        }
        let lt = LTYPES[2..]
            .iter()
            .copied()
            .find(|t| t.eq_ignore_ascii_case(&l.ltype))
            .ok_or_else(|| {
                CadError::new(
                    TABLE_ENTRY_MISSING,
                    format!("an empty drawing has no linetype {:?}", l.ltype),
                    "give Continuous or DASHED; add others in the app",
                )
            })?;
        layers.push((l.name.clone(), l.color, lt));
    }
    let word = Units::from_codes(Some(units), None).word;
    let metric = METRIC.contains(&word);
    let seed = H_LAYERS + layers.len() as u64;
    let mut w = W(Vec::new());

    // HEADER
    w.p(0, "SECTION");
    w.p(2, "HEADER");
    w.all(&[(9, "$ACADVER"), (1, "AC1032")]);
    w.all(&[(9, "$DWGCODEPAGE"), (3, "ANSI_1252")]);
    w.all(&[(9, "$INSBASE"), (10, "0.0"), (20, "0.0"), (30, "0.0")]);
    w.p(9, "$INSUNITS");
    w.p(70, &units.to_string());
    w.all(&[(9, "$MEASUREMENT"), (70, if metric { "1" } else { "0" })]);
    w.all(&[(9, "$CLAYER"), (8, "0")]);
    w.all(&[(9, "$CELTYPE"), (6, "ByLayer")]);
    w.all(&[(9, "$CECOLOR"), (62, "256")]);
    w.all(&[(9, "$TEXTSTYLE"), (7, "Standard")]);
    w.all(&[(9, "$DIMSTYLE"), (2, "Standard")]);
    w.p(9, "$HANDSEED");
    w.h(5, seed);
    w.p(0, "ENDSEC");
    w.all(&[(0, "SECTION"), (2, "CLASSES"), (0, "ENDSEC")]);

    // TABLES
    w.all(&[(0, "SECTION"), (2, "TABLES")]);
    w.table("VPORT", H_VPORT_T, 1);
    w.entry("VPORT", H_VPORT, H_VPORT_T, "AcDbViewportTableRecord");
    w.all(&[
        (2, "*Active"),
        (70, "0"),
        (10, "0.0"),
        (20, "0.0"),
        (11, "1.0"),
        (21, "1.0"),
        (12, "0.0"),
        (22, "0.0"),
        (13, "0.0"),
        (23, "0.0"),
        (14, "10.0"),
        (24, "10.0"),
        (15, "10.0"),
        (25, "10.0"),
        (16, "0.0"),
        (26, "0.0"),
        (36, "1.0"),
        (17, "0.0"),
        (27, "0.0"),
        (37, "0.0"),
        (40, "100.0"),
        (41, "1.5"),
        (42, "50.0"),
        (43, "0.0"),
        (44, "0.0"),
        (50, "0.0"),
        (51, "0.0"),
        (71, "0"),
        (72, "100"),
        (73, "1"),
        (74, "3"),
        (75, "0"),
        (76, "0"),
        (77, "0"),
        (78, "0"),
    ]);
    w.p(0, "ENDTAB");
    w.table("LTYPE", H_LTYPE_T, LTYPES.len());
    // DASHED: the format's own pattern, in inches or (metric) millimetres
    let (dash, gap, total) = if metric {
        ("12.7", "-6.35", "19.05")
    } else {
        ("0.5", "-0.25", "0.75")
    };
    for (i, name) in LTYPES.iter().enumerate() {
        w.entry(
            "LTYPE",
            H_LTYPE + i as u64,
            H_LTYPE_T,
            "AcDbLinetypeTableRecord",
        );
        w.p(2, name);
        w.p(70, "0");
        if *name == "DASHED" {
            w.all(&[
                (3, "Dashed __ __ __ __"),
                (72, "65"),
                (73, "2"),
                (40, total),
            ]);
            w.all(&[(49, dash), (74, "0"), (49, gap), (74, "0")]);
        } else {
            let text = if *name == "Continuous" {
                "Solid line"
            } else {
                ""
            };
            w.all(&[(3, text), (72, "65"), (73, "0"), (40, "0.0")]);
        }
    }
    w.p(0, "ENDTAB");
    w.table("LAYER", H_LAYER_T, 1 + layers.len());
    let all_layers = std::iter::once(("0".to_owned(), 7, "Continuous")).chain(layers);
    for (i, (name, color, lt)) in all_layers.enumerate() {
        let h = if i == 0 {
            H_LAYER0
        } else {
            H_LAYERS + i as u64 - 1
        };
        w.entry("LAYER", h, H_LAYER_T, "AcDbLayerTableRecord");
        w.p(2, &name);
        w.p(70, "0");
        w.p(62, &color.to_string());
        w.p(6, lt);
        w.p(370, "-3");
        w.h(390, H_PLACEHOLDER);
    }
    w.p(0, "ENDTAB");
    w.table("STYLE", H_STYLE_T, 1);
    w.entry("STYLE", H_STYLE, H_STYLE_T, "AcDbTextStyleTableRecord");
    w.all(&[
        (2, "Standard"),
        (70, "0"),
        (40, "0.0"),
        (41, "1.0"),
        (50, "0.0"),
        (71, "0"),
        (42, "2.5"),
        (3, "txt"),
        (4, ""),
    ]);
    w.p(0, "ENDTAB");
    for (name, h) in [("VIEW", H_VIEW_T), ("UCS", H_UCS_T)] {
        w.table(name, h, 0);
        w.p(0, "ENDTAB");
    }
    w.table("APPID", H_APPID_T, 1);
    w.entry("APPID", H_APPID, H_APPID_T, "AcDbRegAppTableRecord");
    w.all(&[(2, "ACAD"), (70, "0")]);
    w.p(0, "ENDTAB");
    w.table("DIMSTYLE", H_DIMSTYLE_T, 1);
    w.all(&[(100, "AcDbDimStyleTable"), (71, "0")]);
    w.p(0, "DIMSTYLE");
    w.h(105, H_DIMSTYLE);
    w.h(330, H_DIMSTYLE_T);
    w.all(&[
        (100, "AcDbSymbolTableRecord"),
        (100, "AcDbDimStyleTableRecord"),
        (2, "Standard"),
        (70, "0"),
    ]);
    w.p(0, "ENDTAB");
    w.table("BLOCK_RECORD", H_BR_T, 2);
    for (name, h, layout) in [
        ("*Model_Space", H_BR_MODEL, H_LAYOUT_MODEL),
        ("*Paper_Space", H_BR_PAPER, H_LAYOUT_PAPER),
    ] {
        w.entry("BLOCK_RECORD", h, H_BR_T, "AcDbBlockTableRecord");
        w.p(2, name);
        w.h(340, layout);
        w.all(&[(70, "0"), (280, "1"), (281, "0")]);
    }
    w.p(0, "ENDTAB");
    w.p(0, "ENDSEC");

    // BLOCKS
    w.all(&[(0, "SECTION"), (2, "BLOCKS")]);
    for (name, rec, begin, end, paper) in [
        (
            "*Model_Space",
            H_BR_MODEL,
            H_BLOCK_MODEL,
            H_ENDBLK_MODEL,
            false,
        ),
        (
            "*Paper_Space",
            H_BR_PAPER,
            H_BLOCK_PAPER,
            H_ENDBLK_PAPER,
            true,
        ),
    ] {
        w.p(0, "BLOCK");
        w.h(5, begin);
        w.h(330, rec);
        w.p(100, "AcDbEntity");
        if paper {
            w.p(67, "1");
        }
        w.all(&[(8, "0"), (100, "AcDbBlockBegin"), (2, name), (70, "0")]);
        w.all(&[(10, "0.0"), (20, "0.0"), (30, "0.0"), (3, name), (1, "")]);
        w.p(0, "ENDBLK");
        w.h(5, end);
        w.h(330, rec);
        w.p(100, "AcDbEntity");
        if paper {
            w.p(67, "1");
        }
        w.all(&[(8, "0"), (100, "AcDbBlockEnd")]);
    }
    w.p(0, "ENDSEC");

    // ENTITIES
    w.all(&[(0, "SECTION"), (2, "ENTITIES"), (0, "ENDSEC")]);

    // OBJECTS
    w.all(&[(0, "SECTION"), (2, "OBJECTS")]);
    w.p(0, "DICTIONARY");
    w.h(5, H_ROOT);
    w.p(330, "0");
    w.all(&[(100, "AcDbDictionary"), (281, "1")]);
    for (name, h) in [
        ("ACAD_GROUP", H_GROUPS),
        ("ACAD_LAYOUT", H_LAYOUTS),
        ("ACAD_MLINESTYLE", H_MLINES),
        ("ACAD_PLOTSETTINGS", H_PLOTSET),
        ("ACAD_PLOTSTYLENAME", H_PLOTSTYLES),
    ] {
        w.p(3, name);
        w.h(350, h);
    }
    let dict = |w: &mut W, h: u64| {
        w.object("DICTIONARY", h, H_ROOT);
        w.all(&[(100, "AcDbDictionary"), (281, "1")]);
    };
    dict(&mut w, H_GROUPS);
    dict(&mut w, H_LAYOUTS);
    for (name, h) in [("Model", H_LAYOUT_MODEL), ("Layout1", H_LAYOUT_PAPER)] {
        w.p(3, name);
        w.h(350, h);
    }
    dict(&mut w, H_MLINES);
    w.p(3, "Standard");
    w.h(350, H_MLINESTYLE);
    dict(&mut w, H_PLOTSET);
    w.object("ACDBDICTIONARYWDFLT", H_PLOTSTYLES, H_ROOT);
    w.all(&[(100, "AcDbDictionary"), (281, "1"), (3, "Normal")]);
    w.h(350, H_PLACEHOLDER);
    w.p(100, "AcDbDictionaryWithDefault");
    w.h(340, H_PLACEHOLDER);
    w.object("ACDBPLACEHOLDER", H_PLACEHOLDER, H_PLOTSTYLES);
    w.object("MLINESTYLE", H_MLINESTYLE, H_MLINES);
    w.all(&[
        (100, "AcDbMlineStyle"),
        (2, "Standard"),
        (70, "0"),
        (3, ""),
        (62, "256"),
        (51, "90.0"),
        (52, "90.0"),
        (71, "2"),
        (49, "0.5"),
        (62, "256"),
        (6, "BYLAYER"),
        (49, "-0.5"),
        (62, "256"),
        (6, "BYLAYER"),
    ]);
    for (name, h, owner, tab) in [
        ("Model", H_LAYOUT_MODEL, H_BR_MODEL, "0"),
        ("Layout1", H_LAYOUT_PAPER, H_BR_PAPER, "1"),
    ] {
        w.object("LAYOUT", h, H_LAYOUTS);
        w.all(&[
            (100, "AcDbPlotSettings"),
            (1, ""),
            (2, "none_device"),
            (4, ""),
            (6, ""),
            (40, "0.0"),
            (41, "0.0"),
            (42, "0.0"),
            (43, "0.0"),
            (44, "0.0"),
            (45, "0.0"),
            (46, "0.0"),
            (47, "0.0"),
            (48, "0.0"),
            (49, "0.0"),
            (140, "0.0"),
            (141, "0.0"),
            (142, "1.0"),
            (143, "1.0"),
            (70, "688"),
            (72, if metric { "1" } else { "0" }),
            (73, "0"),
            (74, "5"),
            (7, ""),
            (75, "16"),
            (147, "1.0"),
            (148, "0.0"),
            (149, "0.0"),
            (100, "AcDbLayout"),
            (1, name),
            (70, "1"),
            (71, tab),
            (10, "0.0"),
            (20, "0.0"),
            (11, "12.0"),
            (21, "9.0"),
            (12, "0.0"),
            (22, "0.0"),
            (32, "0.0"),
            (14, "0.0"),
            (24, "0.0"),
            (34, "0.0"),
            (15, "0.0"),
            (25, "0.0"),
            (35, "0.0"),
            (146, "0.0"),
            (13, "0.0"),
            (23, "0.0"),
            (33, "0.0"),
            (16, "1.0"),
            (26, "0.0"),
            (36, "0.0"),
            (17, "0.0"),
            (27, "1.0"),
            (37, "0.0"),
            (76, "0"),
        ]);
        w.h(330, owner);
    }
    w.p(0, "ENDSEC");
    w.p(0, "EOF");
    Ok(w.0)
}

const EMPTY_ARGS: Spec = Spec {
    verb: "new",
    valued: &["--units"],
    bare: &[],
    words: false,
};

/// [`empty_doc`] from words, for a host that passes a person's or an agent's arguments through
/// as it does a verb's: `--units U [--layer NAME[,COLOR[,LTYPE]]]…` (a layer name never holds a
/// comma). Colour 7 and `Continuous` when not given.
pub fn empty_doc_args(a: &[&str]) -> Result<Vec<u8>, CadError> {
    // --layer may come again: taken here, the rest parsed as usual
    let mut layers = Vec::new();
    let mut rest: Vec<&str> = Vec::with_capacity(a.len());
    let mut i = 0;
    while i < a.len() {
        if a[i] == "--layer" {
            let v = a
                .get(i + 1)
                .ok_or_else(|| args::usage(&EMPTY_ARGS, "--layer needs NAME[,COLOR[,LTYPE]]"))?;
            let mut parts = v.splitn(3, ',');
            let name = parts.next().unwrap_or("");
            let color = match parts.next() {
                None => 7,
                Some(c) => c.trim().parse::<i64>().map_err(|_| {
                    args::usage(
                        &EMPTY_ARGS,
                        format!("--layer {v}: the colour isn't a number"),
                    )
                })?,
            };
            let ltype = parts.next().unwrap_or("Continuous").trim();
            layers.push(NewLayer {
                name: name.to_owned(),
                color,
                ltype: ltype.to_owned(),
            });
            i += 2;
        } else {
            rest.push(a[i]);
            i += 1;
        }
    }
    let parsed = EMPTY_ARGS.parse(&rest)?;
    let units = parsed.get("--units").ok_or_else(|| {
        args::usage(
            &EMPTY_ARGS,
            "a new drawing needs --units U (mm, m, in, ft, …)",
        )
    })?;
    empty_doc(&EmptyDoc {
        units: units.to_owned(),
        layers,
    })
}

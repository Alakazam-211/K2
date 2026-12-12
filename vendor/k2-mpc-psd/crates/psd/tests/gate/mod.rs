//! The round-trip gate: a file read with the vendored full reader and written back with no change
//! must be the same bytes; and one edit to one layer, written, must read back as intended through
//! both readers (the full reader and the pack's own) while every other layer's record and channel
//! data, and every global section the edit doesn't touch, stay byte for byte, compared by layer ID.
//! The byte ranges come from `split`, which reads the format spec on its own.
//!
//! Each edit is checked in a fixed order, and the first check that fails is the cell's finding:
//! `write` (the edit path or the writer refused; through the verbs, `landed`: the kit or the pack
//! refused the call, and `new-version`: the call made one new version by its caller, with its verb,
//! and kept the version it read), `parse` (the written file reads, and splits),
//! `reads-back` (the full reader sees the edit), `pack-agrees` (so does the pack's reader),
//! `edited-record` (the edited record changed only where the edit says), `other-records`,
//! `other-channels`, `edited-channels`, `globals` (every section outside the layers, the layer
//! count, where the layers are, and their alignment), `pack-others` (the pack's reader sees every
//! other layer unchanged).
//!
//! A plant (`Plant`) is a writer fault put in on purpose, after the edit and before the write:
//! the gate must catch each one alone, at its own check.
#![allow(dead_code)]

pub mod split;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use k2_mpc_base::index::{DraftNode, IndexDraft, IndexLimits, INDEX_TEXT_MAX};
use k2_mpc_psd::edit::{self, legacy_name, EditError, LayerEdit};
use k2_mpc_psd::index_psd;
use photocraft_psd::{BlendMode, LayerFlags, LayerNode, MaskData, PsdFile};

use split::{key_text, locate, split, who, Rec, Split};

/// The edit kinds the gate checks: the columns of its table, after `identity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Visibility,
    Rename,
    Opacity,
    Blend,
    Reorder,
    Offset,
    Pixels,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Visibility,
        Kind::Rename,
        Kind::Opacity,
        Kind::Blend,
        Kind::Reorder,
        Kind::Offset,
        Kind::Pixels,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Visibility => "visibility",
            Kind::Rename => "rename",
            Kind::Opacity => "opacity",
            Kind::Blend => "blend",
            Kind::Reorder => "reorder",
            Kind::Offset => "offset",
            Kind::Pixels => "pixels",
        }
    }
}

/// The checks, in the order they run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Write,
    Parse,
    ReadsBack,
    PackAgrees,
    EditedRecord,
    OtherRecords,
    OtherChannels,
    EditedChannels,
    Globals,
    PackOthers,
    /// The verb path: the call landed through the kit (a refusal here is its id).
    Landed,
    /// The verb path: one new version by the caller, its verb recorded, the version read kept.
    NewVersion,
}

impl Check {
    pub fn name(self) -> &'static str {
        match self {
            Check::Write => "write",
            Check::Parse => "parse",
            Check::ReadsBack => "reads-back",
            Check::PackAgrees => "pack-agrees",
            Check::EditedRecord => "edited-record",
            Check::OtherRecords => "other-records",
            Check::OtherChannels => "other-channels",
            Check::EditedChannels => "edited-channels",
            Check::Globals => "globals",
            Check::PackOthers => "pack-others",
            Check::Landed => "landed",
            Check::NewVersion => "new-version",
        }
    }
}

/// A writer fault, one per edit kind, each caught at its own check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plant {
    /// Visibility: the writer also flips the hidden flag of the next record.
    NeighbourFlag,
    /// Rename: the writer drops the edited layer's last tagged block (not its name or ID).
    DropBlock,
    /// Opacity: the writer drops the last global tagged block.
    DropGlobalBlock,
    /// Blend: the writer leaves a group's section divider with the old blend mode.
    SkipDividerBlend,
    /// Reorder: the writer changes a byte of another layer's channel data.
    NeighbourChannel,
    /// Offset: the writer moves the bounds one pixel too far down.
    OffByOne,
    /// Pixels: the writer also changes a byte of the layer's next channel.
    AlsoNextChannel,
}

impl Plant {
    pub const ALL: [Plant; 7] = [
        Plant::NeighbourFlag,
        Plant::DropBlock,
        Plant::DropGlobalBlock,
        Plant::SkipDividerBlend,
        Plant::NeighbourChannel,
        Plant::OffByOne,
        Plant::AlsoNextChannel,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Plant::NeighbourFlag => "neighbour-flag",
            Plant::DropBlock => "drop-block",
            Plant::DropGlobalBlock => "drop-global-block",
            Plant::SkipDividerBlend => "skip-divider-blend",
            Plant::NeighbourChannel => "neighbour-channel",
            Plant::OffByOne => "off-by-one",
            Plant::AlsoNextChannel => "also-next-channel",
        }
    }
    pub fn kind(self) -> Kind {
        match self {
            Plant::NeighbourFlag => Kind::Visibility,
            Plant::DropBlock => Kind::Rename,
            Plant::DropGlobalBlock => Kind::Opacity,
            Plant::SkipDividerBlend => Kind::Blend,
            Plant::NeighbourChannel => Kind::Reorder,
            Plant::OffByOne => Kind::Offset,
            Plant::AlsoNextChannel => Kind::Pixels,
        }
    }
    /// The check that must catch it.
    pub fn expect(self) -> Check {
        match self {
            Plant::NeighbourFlag => Check::OtherRecords,
            Plant::DropBlock => Check::EditedRecord,
            Plant::DropGlobalBlock => Check::Globals,
            Plant::SkipDividerBlend => Check::PackAgrees,
            Plant::NeighbourChannel => Check::OtherChannels,
            Plant::OffByOne => Check::ReadsBack,
            Plant::AlsoNextChannel => Check::EditedChannels,
        }
    }
    pub fn from_name(s: &str) -> Option<Plant> {
        Plant::ALL.into_iter().find(|p| p.name() == s)
    }
}

/// The offset edit's move.
pub const DX: i32 = 7;
pub const DY: i32 = -5;

/// What one edit of one layer came to.
pub enum Outcome {
    Ok,
    Unsupported(String),
    Diff(Check, String),
}

/// One file's row: the identity cell, one cell per kind, and the lines that explain them.
pub struct Row {
    pub identity: String,
    pub cells: Vec<String>,
    pub details: Vec<String>,
}

impl Row {
    /// The table line: `file | identity | visibility | ...`.
    pub fn line(&self, name: &str) -> String {
        let mut s = format!("{name} | {}", self.identity);
        for c in &self.cells {
            s.push_str(" | ");
            s.push_str(c);
        }
        s
    }
}

/// The table's header line.
pub fn header_line() -> String {
    let mut s = "file | identity".to_string();
    for k in Kind::ALL {
        s.push_str(" | ");
        s.push_str(k.name());
    }
    s
}

fn limits() -> IndexLimits {
    IndexLimits::new(100_000, 64, 64 << 20, INDEX_TEXT_MAX)
}

fn index(bytes: &[u8]) -> Result<IndexDraft, String> {
    let mut src = bytes;
    index_psd(&mut src, &limits()).map_err(|e| format!("{e:?}"))
}

/// The identity cell: the bytes the writer writes for the unchanged model, against the file.
pub fn identity(bytes: &[u8], file: &PsdFile, s: &Split) -> String {
    let out = match file.to_bytes() {
        Ok(b) => b,
        Err(e) => return format!("DIFF write refused: {e}"),
    };
    if out == bytes {
        return "OK".into();
    }
    let first = bytes
        .iter()
        .zip(&out)
        .position(|(a, b)| a != b)
        .unwrap_or(bytes.len().min(out.len()));
    format!(
        "DIFF at 0x{first:x} ({}), sizes {} and {}",
        locate(s, first),
        bytes.len(),
        out.len()
    )
}

/// The original file, read every way the gate compares with.
pub struct Orig<'a> {
    pub bytes: &'a [u8],
    pub split: Split,
    pub file: PsdFile,
    pub draft: IndexDraft,
}

/// One file's row. `cap`: at most this many layers per kind, spread evenly over the eligible ones.
pub fn run_file(name: &str, bytes: &[u8], plant: Option<Plant>, cap: usize) -> Row {
    run_file_with(name, bytes, cap, &mut EditWriter { plant })
}

/// One file's row, each cell's edit written by `w`. `cap` as [`run_file`]'s.
pub fn run_file_with(name: &str, bytes: &[u8], cap: usize, w: &mut dyn Writer) -> Row {
    let mut details = Vec::new();
    let fail_row = |why: String| Row {
        identity: format!("DIFF {why}"),
        cells: Kind::ALL.iter().map(|_| "NOT RUN".to_string()).collect(),
        details: vec![],
    };
    let file = match PsdFile::from_bytes(bytes) {
        Ok(f) => f,
        Err(e) => return fail_row(format!("the full reader refused the file: {e}")),
    };
    let s = match split(bytes) {
        Ok(s) => s,
        Err(e) => return fail_row(format!("the splitter refused the file: {e}")),
    };
    let draft = match index(bytes) {
        Ok(d) => d,
        Err(e) => return fail_row(format!("the pack refused the file: {e}")),
    };
    let identity = identity(bytes, &file, &s);
    let orig = Orig {
        bytes,
        split: s,
        file,
        draft,
    };
    // Eligible: a layer with an ID no other layer has, other than a group's closing divider.
    let mut ids: HashMap<u32, usize> = HashMap::new();
    for l in orig.file.layers() {
        if let Some(id) = l.layer_id() {
            *ids.entry(id).or_default() += 1;
        }
    }
    let eligible: Vec<usize> = orig
        .file
        .layers()
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            l.layer_id().is_some_and(|id| ids[&id] == 1)
                && l.section_type() != photocraft_psd::SectionType::BoundingDivider
        })
        .map(|(i, _)| i)
        .collect();
    // What the effects' reference point holds, on the layers the offset edit moves (it moves
    // the point with the layer): per layer with bounds and a two-double `fxrp`, whether it is the
    // bounds' left and top (horizontal first), their top and left, or neither.
    let (mut left_top, mut top_left, mut neither) = (0, 0, 0);
    for l in orig.file.layers() {
        let Some(b) = l.block(b"fxrp").filter(|b| b.data.len() == 16) else {
            continue;
        };
        let movable = !matches!(
            l.section_type(),
            photocraft_psd::SectionType::OpenFolder | photocraft_psd::SectionType::ClosedFolder
        ) && !l
            .blocks
            .iter()
            .any(|b| edit::POSITIONED_KEYS.contains(&&b.key));
        if l.rect.is_empty() || !movable {
            continue;
        }
        let d = |at: usize| f64::from_be_bytes(b.data[at..at + 8].try_into().expect("8 bytes"));
        let (x, y) = (d(0), d(8));
        let (left, top) = (f64::from(l.rect.left), f64::from(l.rect.top));
        if (x, y) == (left, top) {
            left_top += 1;
        } else if (x, y) == (top, left) {
            top_left += 1;
        } else {
            neither += 1;
        }
    }
    if left_top + top_left + neither > 0 {
        details.push(format!(
            "fxrp: {name} left-top {left_top}, top-left {top_left}, neither {neither}"
        ));
    }
    let picked: Vec<usize> = if eligible.len() <= cap {
        eligible.clone()
    } else {
        (0..cap)
            .map(|k| eligible[k * eligible.len() / cap])
            .collect()
    };
    let mut cells = Vec::new();
    for kind in Kind::ALL {
        let (mut ok, mut diffs) = (0usize, Vec::new());
        let mut unsupported: BTreeMap<String, usize> = BTreeMap::new();
        for &i in &picked {
            match one_with(&orig, kind, i, w) {
                Outcome::Ok => ok += 1,
                Outcome::Unsupported(why) => *unsupported.entry(why).or_default() += 1,
                Outcome::Diff(check, why) => {
                    let w = who_of(&orig, i);
                    if diffs.len() < 3 {
                        details.push(format!(
                            "detail: {name} {} {w} {}: {why}",
                            kind.name(),
                            check.name()
                        ));
                    }
                    diffs.push((check, w));
                }
            }
        }
        let u: usize = unsupported.values().sum();
        for (why, n) in &unsupported {
            details.push(format!("unsupported: {name} {} x{n}: {why}", kind.name()));
        }
        let of = if picked.len() < eligible.len() {
            format!(" of {}", eligible.len())
        } else {
            String::new()
        };
        let mut cell = if orig.file.layers().is_empty() {
            "NONE (no layers)".to_string()
        } else if picked.is_empty() {
            "NONE (no layer with its own ID)".to_string()
        } else if let Some((check, w)) = diffs.first() {
            format!(
                "DIFF {} at {} (first {w}) OK {ok}",
                diffs.len(),
                check.name()
            )
        } else if ok == 0 {
            format!("UNSUPPORTED {u}")
        } else {
            format!("OK {ok}")
        };
        if !picked.is_empty() && (ok > 0 || !diffs.is_empty()) && u > 0 {
            let _ = write!(cell, " U {u}");
        }
        cell.push_str(&of);
        cells.push(cell);
    }
    Row {
        identity,
        cells,
        details,
    }
}

fn who_of(o: &Orig<'_>, i: usize) -> String {
    match o.file.layers()[i].layer_id() {
        Some(id) => format!("@lyid:{id}"),
        None => format!("record #{i}"),
    }
}

/// The siblings of the node whose record is `index` (bottom first), and its place among them.
fn siblings(tree: &[LayerNode], index: usize) -> Option<(Vec<LayerNode>, usize)> {
    let mut level = tree.to_vec();
    loop {
        if let Some(at) = level.iter().position(|n| n.index() == index) {
            return Some((level, at));
        }
        let next = level
            .iter()
            .find(|n| match n {
                LayerNode::Group {
                    index: g,
                    divider: Some(d),
                    ..
                } => *d < index && index < *g,
                _ => false,
            })?
            .children()
            .to_vec();
        level = next;
    }
}

fn shift(r: photocraft_psd::Rect) -> photocraft_psd::Rect {
    photocraft_psd::Rect {
        top: r.top + DY,
        left: r.left + DX,
        bottom: r.bottom + DY,
        right: r.right + DX,
    }
}

/// The edit the gate makes of `kind` on record `i`, and what reading it back must show.
struct Planned {
    edit: LayerEdit,
    /// For a reorder: the sibling the layer moves past (its record index in the original).
    past: Option<usize>,
}

fn plan(o: &Orig<'_>, kind: Kind, i: usize) -> Result<Planned, String> {
    let rec = &o.file.layers()[i];
    let edit = match kind {
        Kind::Visibility => LayerEdit::SetVisible(!rec.is_visible()),
        Kind::Rename => LayerEdit::Rename(format!("rt {i} \u{e9}\u{1f600}")),
        Kind::Opacity => LayerEdit::SetOpacity(if rec.opacity == 128 { 64 } else { 128 }),
        Kind::Blend => {
            let now = rec
                .section_divider()
                .and_then(|d| d.blend_mode)
                .unwrap_or(rec.blend_mode);
            LayerEdit::SetBlend(if now == BlendMode::Multiply {
                BlendMode::Screen
            } else {
                BlendMode::Multiply
            })
        }
        Kind::Reorder => {
            let tree = o.file.layer_tree();
            let (sib, at) = siblings(&tree, i).ok_or("the layer is not in the tree")?;
            if at + 1 < sib.len() {
                return Ok(Planned {
                    edit: LayerEdit::Raise,
                    past: Some(sib[at + 1].index()),
                });
            } else if at > 0 {
                return Ok(Planned {
                    edit: LayerEdit::Lower,
                    past: Some(sib[at - 1].index()),
                });
            }
            return Err("no sibling".into());
        }
        Kind::Offset => LayerEdit::Offset { dx: DX, dy: DY },
        Kind::Pixels => {
            let ch = rec
                .channels
                .iter()
                .find(|c| c.id == 0)
                .ok_or("no colour channel 0")?;
            if ch.compression.is_none() {
                return Err("channel 0 stores no data".into());
            }
            let samples = rec
                .decode_channel(0, o.file.header.depth, o.file.header.version)
                .map_err(|e| format!("channel 0 doesn't decode: {e}"))?;
            if samples.is_empty() {
                return Err("an empty layer: no pixels to replace".into());
            }
            LayerEdit::ReplaceChannel {
                channel: 0,
                samples: samples.iter().map(|b| !b).collect(),
            }
        }
    };
    Ok(Planned { edit, past: None })
}

fn put_plant(o: &Orig<'_>, f: &mut PsdFile, plant: Plant, lyid: u32, orig_i: usize) {
    let Ok(t) = edit::layer_index(f, lyid) else {
        return;
    };
    let n = f.layers().len();
    match plant {
        Plant::NeighbourFlag => {
            if n > 1 {
                f.layers_mut()[(t + 1) % n].flags.0 ^= LayerFlags::HIDDEN;
            }
        }
        Plant::DropBlock => {
            let rec = &mut f.layers_mut()[t];
            if let Some(p) = rec
                .blocks
                .iter()
                .rposition(|b| &b.key != b"luni" && &b.key != b"lyid")
            {
                rec.blocks.remove(p);
            }
        }
        Plant::DropGlobalBlock => {
            f.global_blocks.pop();
        }
        Plant::SkipDividerBlend => {
            let was = o.file.layers()[orig_i].blocks.clone();
            let rec = &mut f.layers_mut()[t];
            for b in rec.blocks.iter_mut() {
                if &b.key == b"lsct" || &b.key == b"lsdk" {
                    if let Some(w) = was.iter().find(|w| w.key == b.key) {
                        *b = w.clone();
                    }
                }
            }
        }
        Plant::NeighbourChannel => {
            let others = (t + 1..n).chain(0..t);
            for j in others {
                if let Some(c) = f.layers_mut()[j]
                    .channels
                    .iter_mut()
                    .find(|c| c.compression.is_some() && !c.data.is_empty())
                {
                    let last = c.data.len() - 1;
                    c.data[last] ^= 0x01;
                    break;
                }
            }
        }
        Plant::OffByOne => {
            let r = &mut f.layers_mut()[t].rect;
            r.top += 1;
            r.bottom += 1;
        }
        Plant::AlsoNextChannel => {
            if let Some(c) = f.layers_mut()[t]
                .channels
                .iter_mut()
                .find(|c| c.id != 0 && c.compression.is_some() && !c.data.is_empty())
            {
                let last = c.data.len() - 1;
                c.data[last] ^= 0x01;
            }
        }
    }
}

/// How a cell's edit is made and written: by the edit path and the vendored writer
/// ([`EditWriter`], the gate's own), or by the pack's verbs through the kit
/// (`tests/verbs_corpus.rs`). The gate's checks then read what it wrote.
pub trait Writer {
    /// Writes `edit` of the layer `lyid` (record `i` of the original) as a new file: its bytes, or
    /// the cell's outcome when it doesn't (`Unsupported`: the edit refuses this layer; `Diff`: a
    /// fault at the writer's own check).
    fn write(
        &mut self,
        o: &Orig<'_>,
        kind: Kind,
        i: usize,
        lyid: u32,
        edit: &LayerEdit,
    ) -> Result<Vec<u8>, Outcome>;
}

/// The gate's own writer: the edit path, then the vendored writer, with `plant` put in between.
pub struct EditWriter {
    /// The writer fault for this run.
    pub plant: Option<Plant>,
}

impl Writer for EditWriter {
    fn write(
        &mut self,
        o: &Orig<'_>,
        kind: Kind,
        i: usize,
        lyid: u32,
        edit: &LayerEdit,
    ) -> Result<Vec<u8>, Outcome> {
        let mut f = o.file.clone();
        match edit::apply(&mut f, lyid, edit) {
            Ok(()) => {}
            Err(e @ (EditError::Unsupported(_) | EditError::UnsupportedBlock(..))) => {
                return Err(Outcome::Unsupported(e.to_string()))
            }
            Err(e) => return Err(Outcome::Diff(Check::Write, e.to_string())),
        }
        if let Some(p) = self.plant.filter(|p| p.kind() == kind) {
            put_plant(o, &mut f, p, lyid, i);
        }
        f.to_bytes()
            .map_err(|e| Outcome::Diff(Check::Write, format!("the writer refused: {e}")))
    }
}

/// One edit of one layer, written and checked.
pub fn one(o: &Orig<'_>, kind: Kind, i: usize, plant: Option<Plant>) -> Outcome {
    one_with(o, kind, i, &mut EditWriter { plant })
}

/// One edit of one layer, written by `w` and checked.
pub fn one_with(o: &Orig<'_>, kind: Kind, i: usize, w: &mut dyn Writer) -> Outcome {
    let lyid = o.file.layers()[i]
        .layer_id()
        .expect("an eligible layer has an ID");
    let planned = match plan(o, kind, i) {
        Ok(p) => p,
        Err(why) => return Outcome::Unsupported(why),
    };
    let written = match w.write(o, kind, i, lyid, &planned.edit) {
        Ok(b) => b,
        Err(out) => return out,
    };
    match checks(o, kind, i, lyid, &planned, &written) {
        Ok(()) => Outcome::Ok,
        Err((c, why)) => Outcome::Diff(c, why),
    }
}

type Found = Result<(), (Check, String)>;

fn fail<T>(c: Check, why: impl Into<String>) -> Result<T, (Check, String)> {
    Err((c, why.into()))
}

/// Each record's key: its layer ID (or none), and its place among records with the same.
fn record_keys(s: &Split) -> Vec<(Option<u32>, usize)> {
    let mut seen: HashMap<Option<u32>, usize> = HashMap::new();
    let Some(l) = &s.layers else {
        return Vec::new();
    };
    l.records
        .iter()
        .map(|r| {
            let n = seen.entry(r.lyid).or_default();
            *n += 1;
            (r.lyid, *n - 1)
        })
        .collect()
}

fn checks(o: &Orig<'_>, kind: Kind, i: usize, lyid: u32, planned: &Planned, w: &[u8]) -> Found {
    // parse
    let wf = PsdFile::from_bytes(w).map_err(|e| (Check::Parse, format!("full reader: {e}")))?;
    let ws = split(w).map_err(|e| (Check::Parse, format!("splitter: {e}")))?;
    let wt = edit::layer_index(&wf, lyid)
        .map_err(|e| (Check::Parse, format!("the edited layer: {e}")))?;
    let (ol, wl) = match (&o.split.layers, &ws.layers) {
        (Some(a), Some(b)) => (a, b),
        _ => return fail(Check::Parse, "the written file's layers don't split"),
    };
    if wl.records.len() != ol.records.len() || wf.layers().len() != ol.records.len() {
        return fail(Check::Parse, "a different number of layer records");
    }

    // reads-back: the full reader
    let orec = &o.file.layers()[i];
    let wrec = &wf.layers()[wt];
    match &planned.edit {
        LayerEdit::SetVisible(v) => {
            if wrec.is_visible() != *v {
                return fail(Check::ReadsBack, "visibility");
            }
        }
        LayerEdit::Rename(n) => {
            if wrec.name() != *n || wrec.name != legacy_name(n) {
                return fail(Check::ReadsBack, "name");
            }
        }
        LayerEdit::SetOpacity(v) => {
            if wrec.opacity != *v {
                return fail(Check::ReadsBack, "opacity");
            }
        }
        LayerEdit::SetBlend(m) => {
            if wrec.blend_mode != *m {
                return fail(Check::ReadsBack, "blend mode");
            }
        }
        LayerEdit::Raise | LayerEdit::Lower => {
            let past = planned.past.expect("a reorder names its sibling");
            let past_id = o.file.layers()[past].layer_id();
            let ids = |f: &PsdFile, sib: &[LayerNode]| -> Vec<Option<u32>> {
                sib.iter()
                    .map(|n| f.layers()[n.index()].layer_id())
                    .collect()
            };
            let (osib, _) = siblings(&o.file.layer_tree(), i).expect("planned from the tree");
            let mut want = ids(&o.file, &osib);
            let a = want.iter().position(|x| *x == Some(lyid));
            let b = want.iter().position(|x| *x == past_id);
            match (a, b) {
                (Some(a), Some(b)) => want.swap(a, b),
                _ => return fail(Check::ReadsBack, "the siblings have no IDs to compare"),
            }
            let got = siblings(&wf.layer_tree(), wt).map(|(s, _)| ids(&wf, &s));
            if got.as_deref() != Some(&want[..]) {
                return fail(Check::ReadsBack, "the order among the siblings");
            }
        }
        LayerEdit::Offset { .. } => {
            if wrec.rect != shift(orec.rect) {
                return fail(Check::ReadsBack, "bounds");
            }
            match (&orec.mask, &wrec.mask) {
                (MaskData::Mask(a), MaskData::Mask(b)) => {
                    if b.rect != shift(a.rect)
                        || b.real.map(|r| r.rect) != a.real.map(|r| shift(r.rect))
                    {
                        return fail(Check::ReadsBack, "mask bounds");
                    }
                }
                (a, b) if a == b => {}
                _ => return fail(Check::ReadsBack, "the mask changed kind"),
            }
        }
        LayerEdit::ReplaceChannel { channel, samples } => {
            match wrec.decode_channel(*channel, wf.header.depth, wf.header.version) {
                Ok(got) if got == *samples => {}
                Ok(_) => return fail(Check::ReadsBack, "the new samples"),
                Err(e) => {
                    return fail(Check::ReadsBack, format!("the channel doesn't decode: {e}"))
                }
            }
        }
    }

    // pack-agrees: the pack's reader
    let wd = index(w).map_err(|e| (Check::PackAgrees, format!("the pack refused it: {e}")))?;
    let key = format!("@lyid:{lyid}");
    let on = node_by_key(&o.draft, &key);
    let wn = node_by_key(&wd, &key);
    let (Some((oi, on)), Some((wi, wn))) = (on, wn) else {
        return fail(Check::PackAgrees, "no node with the layer's key");
    };
    match &planned.edit {
        LayerEdit::SetVisible(v) => {
            if wn.visible != *v {
                return fail(Check::PackAgrees, "visibility");
            }
        }
        LayerEdit::Rename(n) => {
            if wn.name != *n {
                return fail(Check::PackAgrees, "name");
            }
        }
        LayerEdit::SetOpacity(v) => {
            if wn.attrs.get("opacity") != Some(&v.to_string()) {
                return fail(Check::PackAgrees, "opacity");
            }
        }
        LayerEdit::SetBlend(m) => {
            let want = String::from_utf8_lossy(&m.key()).trim_end().to_string();
            if wn.attrs.get("blend") != Some(&want) {
                return fail(Check::PackAgrees, "blend mode");
            }
        }
        LayerEdit::Raise | LayerEdit::Lower => {
            let past = planned.past.expect("a reorder names its sibling");
            let past_key = o.file.layers()[past]
                .layer_id()
                .map(|id| format!("@lyid:{id}"));
            let mut want = sibling_ids(&o.draft, oi);
            let a = want.iter().position(|x| *x == key);
            let b = past_key.and_then(|k| want.iter().position(|x| *x == k));
            match (a, b) {
                (Some(a), Some(b)) => want.swap(a, b),
                _ => return fail(Check::PackAgrees, "the sibling nodes have no keys"),
            }
            if sibling_ids(&wd, wi) != want {
                return fail(Check::PackAgrees, "the order among the sibling nodes");
            }
        }
        LayerEdit::Offset { .. } => {
            let want = on.bounds.map(|b| {
                (
                    b.left + DX as i64,
                    b.top + DY as i64,
                    b.right + DX as i64,
                    b.bottom + DY as i64,
                )
            });
            if wn.bounds.map(|b| (b.left, b.top, b.right, b.bottom)) != want {
                return fail(Check::PackAgrees, "bounds");
            }
        }
        LayerEdit::ReplaceChannel { .. } => {
            if wn.content == on.content || wn.record != on.record {
                return fail(Check::PackAgrees, "the content digest alone changes");
            }
        }
    }

    // edited-record
    let (ob, wb) = (o.bytes, w);
    let orr = &ol.records[i];
    let wrr = &wl.records[wt];
    edited_record(o, i, &planned.edit, orr, wrr, w).map_err(|why| (Check::EditedRecord, why))?;

    // other-records and other-channels, by key
    let okeys = record_keys(&o.split);
    let wkeys = record_keys(&ws);
    let wpos: HashMap<(Option<u32>, usize), usize> =
        wkeys.iter().enumerate().map(|(j, k)| (*k, j)).collect();
    let mut pairs = Vec::new();
    for (j, k) in okeys.iter().enumerate() {
        if j == i {
            continue;
        }
        let Some(&wj) = wpos.get(k) else {
            return fail(
                Check::OtherRecords,
                format!("{} is gone", who(&ol.records[j], j)),
            );
        };
        pairs.push((j, wj));
    }
    for &(j, wj) in &pairs {
        if ob[ol.records[j].whole.clone()] != wb[wl.records[wj].whole.clone()] {
            return fail(
                Check::OtherRecords,
                format!("{} differs", who(&ol.records[j], j)),
            );
        }
    }
    for &(j, wj) in &pairs {
        for (c, (a, b)) in ol.channel_data[j]
            .iter()
            .zip(&wl.channel_data[wj])
            .enumerate()
        {
            if ob[a.clone()] != wb[b.clone()] {
                return fail(
                    Check::OtherChannels,
                    format!(
                        "{} channel {}",
                        who(&ol.records[j], j),
                        ol.records[j].channels[c].0
                    ),
                );
            }
        }
    }

    // edited-channels
    for (c, (a, b)) in ol.channel_data[i]
        .iter()
        .zip(&wl.channel_data[wt])
        .enumerate()
    {
        let id = orr.channels[c].0;
        if let LayerEdit::ReplaceChannel { channel, .. } = &planned.edit {
            if id == *channel {
                // its samples were checked; its compression must be the original's
                if ob.get(a.start..a.start + 2) != wb.get(b.start..b.start + 2) {
                    return fail(Check::EditedChannels, format!("channel {id}: compression"));
                }
                continue;
            }
        }
        if ob[a.clone()] != wb[b.clone()] {
            return fail(Check::EditedChannels, format!("channel {id}"));
        }
    }

    // globals
    let perm: Option<Vec<usize>> = matches!(kind, Kind::Reorder).then(|| {
        let opos: HashMap<(Option<u32>, usize), usize> =
            okeys.iter().enumerate().map(|(j, k)| (*k, j)).collect();
        wkeys.iter().map(|k| opos[k]).collect()
    });
    globals(o, &ws, w, perm.as_deref()).map_err(|why| (Check::Globals, why))?;

    // pack-others
    pack_others(&o.draft, &wd, &key).map_err(|why| (Check::PackOthers, why))?;
    Ok(())
}

fn node_by_key<'a>(d: &'a IndexDraft, key: &str) -> Option<(usize, &'a DraftNode)> {
    d.nodes
        .iter()
        .enumerate()
        .find(|(_, n)| n.key.as_deref() == Some(key))
}

/// Each node's identity: its key, else its kind and its place among the keyless nodes.
fn node_ids(d: &IndexDraft) -> Vec<String> {
    let mut keyless = 0usize;
    d.nodes
        .iter()
        .map(|n| match &n.key {
            Some(k) => k.clone(),
            None => {
                keyless += 1;
                format!("(no key {} #{keyless})", n.kind)
            }
        })
        .collect()
}

fn sibling_ids(d: &IndexDraft, i: usize) -> Vec<String> {
    let ids = node_ids(d);
    let parent = d.nodes[i].parent;
    d.nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent == parent)
        .map(|(j, _)| ids[j].clone())
        .collect()
}

fn pack_others(od: &IndexDraft, wd: &IndexDraft, edited: &str) -> Result<(), String> {
    if od.attrs != wd.attrs {
        return Err("the document's attributes".into());
    }
    if od.nodes.len() != wd.nodes.len() {
        return Err(format!("{} nodes, then {}", od.nodes.len(), wd.nodes.len()));
    }
    let (oids, wids) = (node_ids(od), node_ids(wd));
    let wat: HashMap<&str, usize> = wids
        .iter()
        .enumerate()
        .map(|(j, k)| (k.as_str(), j))
        .collect();
    for (j, id) in oids.iter().enumerate() {
        if id == edited {
            continue;
        }
        let Some(&wj) = wat.get(id.as_str()) else {
            return Err(format!("{id} is gone"));
        };
        let parent = |ids: &[String], n: &DraftNode| n.parent.map(|p| ids[p as usize].clone());
        if parent(&oids, &od.nodes[j]) != parent(&wids, &wd.nodes[wj]) {
            return Err(format!("{id}: its parent"));
        }
        let (mut a, mut b) = (od.nodes[j].clone(), wd.nodes[wj].clone());
        a.parent = None;
        b.parent = None;
        if a != b {
            return Err(format!("{id}: the node"));
        }
    }
    Ok(())
}

/// The edited record changed only where the edit says.
fn edited_record(
    o: &Orig<'_>,
    i: usize,
    e: &LayerEdit,
    or: &Rec,
    wr: &Rec,
    w: &[u8],
) -> Result<(), String> {
    let ob = o.bytes;
    let same =
        |a: &std::ops::Range<usize>, b: &std::ops::Range<usize>| ob[a.clone()] == w[b.clone()];
    // bounds
    let rect_ok = match e {
        LayerEdit::Offset { .. } => {
            let r = |b: &[u8], at: usize| {
                i32::from_be_bytes(b[at..at + 4].try_into().expect("4 bytes"))
            };
            let (os, ws) = (or.rect.start, wr.rect.start);
            r(w, ws) == r(ob, os) + DY
                && r(w, ws + 4) == r(ob, os + 4) + DX
                && r(w, ws + 8) == r(ob, os + 8) + DY
                && r(w, ws + 12) == r(ob, os + 12) + DX
        }
        _ => same(&or.rect, &wr.rect),
    };
    if !rect_ok {
        return Err("bounds".into());
    }
    // channel table
    if or.channels.len() != wr.channels.len() {
        return Err("the number of channels".into());
    }
    for (a, b) in or.channels.iter().zip(&wr.channels) {
        let replaced = matches!(e, LayerEdit::ReplaceChannel { channel, .. } if *channel == a.0);
        if a.0 != b.0 || (a.1 != b.1 && !replaced) {
            return Err(format!("channel table at channel {}", a.0));
        }
    }
    // signature, blend key, opacity, clipping, flags, filler
    let (of, wf) = (&ob[or.fixed.clone()], &w[wr.fixed.clone()]);
    let mut want = of.to_vec();
    match e {
        LayerEdit::SetBlend(m) => want[4..8].copy_from_slice(&m.key()),
        LayerEdit::SetOpacity(v) => want[8] = *v,
        LayerEdit::SetVisible(v) => {
            want[10] = if *v {
                of[10] & !LayerFlags::HIDDEN
            } else {
                of[10] | LayerFlags::HIDDEN
            }
        }
        _ => {}
    }
    if wf != want.as_slice() {
        return Err("blend, opacity, clipping, flags or filler".into());
    }
    // mask
    let mask_ok = match (e, &o.file.layers()[i].mask) {
        (LayerEdit::Offset { .. }, MaskData::Mask(m)) => {
            let mut want = ob[or.mask.clone()].to_vec();
            shift_rect_bytes(&mut want, 0);
            if m.real.is_some() {
                let at = if m.real_first {
                    20
                } else {
                    let pf = want.get(18).copied().unwrap_or(0);
                    19 + param_bytes(pf) + 2
                };
                shift_rect_bytes(&mut want, at);
            }
            want == w[wr.mask.clone()]
        }
        _ => same(&or.mask, &wr.mask),
    };
    if !mask_ok {
        return Err("mask".into());
    }
    if !same(&or.ranges, &wr.ranges) {
        return Err("blending ranges".into());
    }
    // name
    let name_ok = match e {
        LayerEdit::Rename(n) => {
            let l = legacy_name(n);
            let mut want = vec![l.len() as u8];
            want.extend(&l);
            while !want.len().is_multiple_of(4) {
                want.push(0);
            }
            want == w[wr.name.clone()]
        }
        _ => same(&or.name, &wr.name),
    };
    if !name_ok {
        return Err("legacy name".into());
    }
    // blocks: in order, byte for byte, but the ones the edit rewrites
    let mut ob_blocks = or.blocks.iter().peekable();
    let mut wb_blocks = wr.blocks.iter().peekable();
    loop {
        match (ob_blocks.next(), wb_blocks.next()) {
            (None, None) => break,
            (Some(a), Some(b)) if a.key == b.key => {
                let rewritten = match (e, &a.key) {
                    (LayerEdit::Rename(n), b"luni") => {
                        if w[b.data.clone()] != luni(n)[..] {
                            return Err("block 'luni'".into());
                        }
                        true
                    }
                    (LayerEdit::SetBlend(m), k)
                        if (k == b"lsct" || k == b"lsdk")
                            && a.data.len() >= 12
                            && ob[a.data.start + 4..a.data.start + 8] == *b"8BIM" =>
                    {
                        let mut want = ob[a.data.clone()].to_vec();
                        want[8..12].copy_from_slice(&m.key());
                        if w[b.data.clone()] != want[..] {
                            return Err(format!("block {}", key_text(&a.key)));
                        }
                        true
                    }
                    (LayerEdit::Offset { .. }, b"fxrp") if a.data.len() == 16 => {
                        let d = |at: usize| {
                            f64::from_be_bytes(ob[at..at + 8].try_into().expect("8 bytes"))
                        };
                        let mut want = (d(a.data.start) + f64::from(DX)).to_be_bytes().to_vec();
                        want.extend((d(a.data.start + 8) + f64::from(DY)).to_be_bytes());
                        if w[b.data.clone()] != want[..] || b.whole.len() != a.whole.len() {
                            return Err("block 'fxrp'".into());
                        }
                        true
                    }
                    _ => false,
                };
                if !rewritten && !same(&a.whole, &b.whole) {
                    return Err(format!("block {}", key_text(&a.key)));
                }
            }
            (None, Some(b))
                if matches!(e, LayerEdit::Rename(_))
                    && &b.key == b"luni"
                    && wb_blocks.peek().is_none() =>
            {
                if let LayerEdit::Rename(n) = e {
                    if w[b.data.clone()] != luni(n)[..] {
                        return Err("the added block 'luni'".into());
                    }
                }
            }
            (a, b) => {
                let k =
                    |x: Option<&split::Block>| x.map_or("none".to_string(), |x| key_text(&x.key));
                return Err(format!("blocks: {} where {} was", k(b), k(a)));
            }
        }
    }
    if !same(&or.trailing, &wr.trailing) {
        return Err("trailing bytes".into());
    }
    Ok(())
}

fn param_bytes(pf: u8) -> usize {
    usize::from(pf & 1 != 0)
        + 8 * usize::from(pf & 2 != 0)
        + usize::from(pf & 4 != 0)
        + 8 * usize::from(pf & 8 != 0)
}

fn shift_rect_bytes(b: &mut [u8], at: usize) {
    if b.len() < at + 16 {
        return;
    }
    for (k, d) in [(0, DY), (4, DX), (8, DY), (12, DX)] {
        let p = at + k;
        let v = i32::from_be_bytes(b[p..p + 4].try_into().expect("4 bytes")) + d;
        b[p..p + 4].copy_from_slice(&v.to_be_bytes());
    }
}

/// A `luni` block's data: the UTF-16 length, the units, zeros to a multiple of four.
fn luni(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut d = (units.len() as u32).to_be_bytes().to_vec();
    for u in units {
        d.extend(u.to_be_bytes());
    }
    while !d.len().is_multiple_of(4) {
        d.push(0);
    }
    d
}

/// Every section outside the layers byte for byte; the layer count, where the layers are and
/// their alignment; for a reorder, the per-layer resources moved with their records.
fn globals(o: &Orig<'_>, ws: &Split, w: &[u8], perm: Option<&[usize]>) -> Result<(), String> {
    let (ob, os) = (o.bytes, &o.split);
    let same =
        |a: &std::ops::Range<usize>, b: &std::ops::Range<usize>| ob[a.clone()] == w[b.clone()];
    if !same(&os.header, &ws.header) {
        return Err("header".into());
    }
    if !same(&os.color_mode, &ws.color_mode) {
        return Err("colour mode data".into());
    }
    if os.resources.len() != ws.resources.len() {
        return Err("the number of image resources".into());
    }
    for ((id, a), (wid, b)) in os.resources.iter().zip(&ws.resources) {
        if id != wid {
            return Err(format!("image resource {id} became {wid}"));
        }
        let per_layer = edit::PER_LAYER_RESOURCES.iter().find(|(r, _)| r == id);
        match (perm, per_layer) {
            (Some(p), Some(&(_, width))) => {
                let mut want = ob[a.clone()].to_vec();
                let nl = usize::from(want[6]);
                let at = 6 + (1 + nl).next_multiple_of(2) + 4;
                let data = &ob[a.start + at..a.end];
                let len =
                    u32::from_be_bytes(want[at - 4..at].try_into().expect("4 bytes")) as usize;
                if len == p.len() * width {
                    for (new, &old) in p.iter().enumerate() {
                        want[at + new * width..at + (new + 1) * width]
                            .copy_from_slice(&data[old * width..(old + 1) * width]);
                    }
                }
                if want != w[b.clone()] {
                    return Err(format!("image resource {id}: its per-layer entries"));
                }
            }
            _ => {
                if !same(a, b) {
                    return Err(format!("image resource {id}"));
                }
            }
        }
    }
    let (ol, wl) = match (&os.layers, &ws.layers) {
        (Some(a), Some(b)) => (a, b),
        _ => return Err("the layers".into()),
    };
    if !same(&ol.count, &wl.count) {
        return Err("layer count".into());
    }
    if ol.in_block != wl.in_block {
        return Err("where the layers are".into());
    }
    let zeros = |b: &[u8], r: &std::ops::Range<usize>| b[r.clone()].iter().all(|&x| x == 0);
    if zeros(ob, &ol.padding) && !zeros(w, &wl.padding) {
        return Err("layer info padding is no longer zeros".into());
    }
    let body_len = |s: &Split, l: &split::Layers| -> usize {
        match l.in_block {
            Some(k) => s.global_blocks[k].data.len(),
            None => l.padding.end - l.count.start,
        }
    };
    if body_len(os, ol).is_multiple_of(4) && !body_len(ws, wl).is_multiple_of(4) {
        return Err("the layer info's length is no longer a multiple of four".into());
    }
    match (&os.global_mask, &ws.global_mask) {
        (Some(a), Some(b)) if same(a, b) => {}
        (None, None) => {}
        _ => return Err("global layer mask".into()),
    }
    if os.global_blocks.len() != ws.global_blocks.len() {
        return Err(format!(
            "{} global blocks, then {}",
            os.global_blocks.len(),
            ws.global_blocks.len()
        ));
    }
    for (k, (a, b)) in os.global_blocks.iter().zip(&ws.global_blocks).enumerate() {
        if Some(k) == ol.in_block {
            if ob[a.whole.start..a.whole.start + 8] != w[b.whole.start..b.whole.start + 8] {
                return Err(format!("the layers' block {}", key_text(&a.key)));
            }
            let pad = |r: &split::Block| r.whole.end - r.data.end;
            if (pad(a) + a.data.len()).is_multiple_of(4)
                && !(pad(b) + b.data.len()).is_multiple_of(4)
            {
                return Err("the layers' block is no longer padded to four".into());
            }
            continue;
        }
        if !same(&a.whole, &b.whole) {
            return Err(format!("global block {}", key_text(&a.key)));
        }
    }
    if !same(&os.lm_trailing, &ws.lm_trailing) {
        return Err("layer and mask trailing bytes".into());
    }
    if !same(&os.image, &ws.image) {
        return Err("merged image data".into());
    }
    Ok(())
}

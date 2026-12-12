//! The layer edit path: one edit to one layer of a fully read file, the layer named by its layer
//! ID (`lyid`), then the whole file written back by the vendored writer. The pack's verbs
//! ([`crate::verbs`]) make every edit through it; the round-trip gate (`tests/roundtrip.rs` on
//! generated files, `tests/roundtrip_corpus.rs` on the public corpus, and
//! `tests/verbs_corpus.rs` through the verbs themselves) shows, file by file and edit by edit,
//! that a written file keeps every untouched layer byte for byte.
//!
//! Each edit changes only what it names, and refuses ([`EditError::Unsupported`]) a layer where
//! doing it right would mean rewriting data the vendored model keeps opaque: moving a text,
//! smart-object or vector layer (their positions live in descriptors), moving a group, or
//! replacing pixels a layer derives from other data (text, shapes, fills, adjustments).

use std::fmt;

use photocraft_psd::{
    BlendMode, LayerNode, LayerRecord, MaskData, PsdError, PsdFile, SectionType, TaggedBlock,
};

/// One edit to one layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerEdit {
    /// Shows (`true`) or hides the layer: bit 1 of the record's flags.
    SetVisible(bool),
    /// Renames the layer: the record's legacy name (ASCII, any other character as `?`, at most
    /// 255 bytes) and its `luni` block (added at the end of the blocks when there is none).
    Rename(String),
    /// Sets the opacity, 0 to 255.
    SetOpacity(u8),
    /// Sets the blend mode: the record's, and for a group its section divider's (`lsct`, `lsdk`)
    /// too, where a group's blend mode is read from.
    SetBlend(BlendMode),
    /// Moves the layer (a group with everything in it) one place up among its siblings, above
    /// the sibling over it.
    Raise,
    /// Moves the layer (a group with everything in it) one place down among its siblings, below
    /// the sibling under it.
    Lower,
    /// Moves a pixel layer by `dx`, `dy`: its bounds, its raster mask's (and the real mask's),
    /// and its effects' reference point (`fxrp`).
    Offset {
        /// Pixels to the right.
        dx: i32,
        /// Pixels down.
        dy: i32,
    },
    /// Replaces one channel's samples (planar, big-endian, the size of the channel's rectangle),
    /// encoded with the channel's own compression.
    ReplaceChannel {
        /// The channel's ID: 0 and up for colour, -1 transparency, -2 and -3 masks.
        channel: i16,
        /// The new samples.
        samples: Vec<u8>,
    },
}

/// Why an edit was not made.
#[derive(Debug)]
pub enum EditError {
    /// No layer has this ID.
    NoLayer(u32),
    /// More than one layer has this ID.
    AmbiguousLayer(u32),
    /// The edit doesn't apply to this layer, and why.
    Unsupported(&'static str),
    /// The edit doesn't apply to this layer because of one of its tagged blocks: why, and the
    /// block's key.
    UnsupportedBlock(&'static str, [u8; 4]),
    /// The vendored codec refused it.
    Codec(PsdError),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::NoLayer(id) => write!(f, "no layer has ID {id}"),
            EditError::AmbiguousLayer(id) => write!(f, "more than one layer has ID {id}"),
            EditError::Unsupported(why) => write!(f, "unsupported: {why}"),
            EditError::UnsupportedBlock(why, key) => {
                write!(
                    f,
                    "unsupported: {why} (block {})",
                    String::from_utf8_lossy(key)
                )
            }
            EditError::Codec(e) => write!(f, "codec: {e}"),
        }
    }
}

impl std::error::Error for EditError {}

impl From<PsdError> for EditError {
    fn from(e: PsdError) -> Self {
        EditError::Codec(e)
    }
}

/// Blocks that carry a layer's position or shape in coordinates of their own: moving the layer
/// would mean rewriting them. Text (`TySh`, `tySh`), smart objects (`SoLd`, `SoLE`, `PlLd`,
/// `plLd`), vector masks and shapes (`vmsk`, `vsms`, `vogk`, `vscg`) and artboards (`artb`,
/// `artd`, `abdd`). The effects' reference point (`fxrp`) moves with the layer instead.
pub const POSITIONED_KEYS: [&[u8; 4]; 13] = [
    b"TySh", b"tySh", b"SoLd", b"SoLE", b"PlLd", b"plLd", b"vmsk", b"vsms", b"vogk", b"vscg",
    b"artb", b"artd", b"abdd",
];

/// Blocks that make a layer's pixels derived data (text, smart objects, shapes, fills and
/// adjustments): an app renders them again, so replacing them is not an edit of the layer.
pub const DERIVED_PIXEL_KEYS: [&[u8; 4]; 30] = [
    b"TySh", b"tySh", b"SoLd", b"SoLE", b"PlLd", b"plLd", b"vmsk", b"vsms", b"vogk", b"SoCo",
    b"GdFl", b"PtFl", b"levl", b"curv", b"brit", b"blnc", b"hue2", b"hue ", b"selc", b"mixr",
    b"grdm", b"phfl", b"expA", b"vibA", b"thrs", b"post", b"nvrt", b"blwh", b"clrL", b"CgEd",
];

/// Image resources that hold one entry per layer record, in record order: layer group info
/// (1026, two bytes each) and layer groups enabled (1072, one byte each). A reorder moves their
/// entries with the records.
pub const PER_LAYER_RESOURCES: [(u16, usize); 2] = [(1026, 2), (1072, 1)];

/// The index of the one record whose `lyid` is `layer_id`.
pub fn layer_index(file: &PsdFile, layer_id: u32) -> Result<usize, EditError> {
    let mut found = None;
    for (i, l) in file.layers().iter().enumerate() {
        if l.layer_id() == Some(layer_id) {
            if found.is_some() {
                return Err(EditError::AmbiguousLayer(layer_id));
            }
            found = Some(i);
        }
    }
    found.ok_or(EditError::NoLayer(layer_id))
}

/// The legacy (Pascal) name bytes for `name`: ASCII, any other character as `?`, at most 255.
pub fn legacy_name(name: &str) -> Vec<u8> {
    name.chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c as u8
            } else {
                b'?'
            }
        })
        .take(255)
        .collect()
}

fn first_of(record: &LayerRecord, keys: &[&[u8; 4]]) -> Option<[u8; 4]> {
    record
        .blocks
        .iter()
        .map(|b| b.key)
        .find(|k| keys.contains(&k))
}

fn is_closing_divider(record: &LayerRecord) -> bool {
    record.section_type() == SectionType::BoundingDivider
}

fn is_group(record: &LayerRecord) -> bool {
    matches!(
        record.section_type(),
        SectionType::OpenFolder | SectionType::ClosedFolder
    )
}

/// The records a node spans: itself, or for a group its closing divider up to its own record.
fn span(node: &LayerNode) -> Result<(usize, usize), EditError> {
    match node {
        LayerNode::Layer { index } => Ok((*index, *index)),
        LayerNode::Group {
            index,
            divider: Some(d),
            ..
        } if d < index => Ok((*d, *index)),
        LayerNode::Group { .. } => Err(EditError::Unsupported(
            "a group without its closing divider below it",
        )),
    }
}

/// The siblings of the node whose record is `index`, and its place among them.
fn siblings_of(tree: &[LayerNode], index: usize) -> Option<(&[LayerNode], usize)> {
    let mut level = tree;
    loop {
        if let Some(at) = level.iter().position(|n| n.index() == index) {
            return Some((level, at));
        }
        // Descend into the group whose span holds the record.
        let next = level.iter().find(|n| match n {
            LayerNode::Group {
                index: g,
                divider: Some(d),
                ..
            } => *d < index && index < *g,
            _ => false,
        })?;
        level = next.children();
    }
}

/// Applies `edit` to the layer whose ID is `layer_id`. On an error the file is unchanged.
pub fn apply(file: &mut PsdFile, layer_id: u32, edit: &LayerEdit) -> Result<(), EditError> {
    let at = layer_index(file, layer_id)?;
    if is_closing_divider(&file.layers()[at]) {
        return Err(EditError::Unsupported("a group's closing divider"));
    }
    // A layer info whose length was a multiple of four, zero-padded, stays so when its length
    // changes (readers that step over a global layer block in four-byte units misread what
    // follows one that isn't).
    let version = file.header.version;
    let before = match &file.layer_info {
        Some(info) => {
            let unpadded = info.unpadded_len(version)?;
            let pad = info.padding.as_deref();
            let zeros = pad.is_none_or(|p| p.iter().all(|&b| b == 0));
            let default = unpadded % 2;
            let total = unpadded + pad.map_or(default, |p| p.len() as u64);
            Some((unpadded, zeros && total.is_multiple_of(4)))
        }
        None => None,
    };
    match edit {
        LayerEdit::SetVisible(v) => file.layers_mut()[at].flags.set_hidden(!v),
        LayerEdit::SetOpacity(v) => file.layers_mut()[at].opacity = *v,
        LayerEdit::Rename(name) => rename(&mut file.layers_mut()[at], name),
        LayerEdit::SetBlend(mode) => set_blend(&mut file.layers_mut()[at], *mode),
        LayerEdit::Raise | LayerEdit::Lower => reorder(file, at, *edit == LayerEdit::Raise)?,
        LayerEdit::Offset { dx, dy } => offset(&mut file.layers_mut()[at], *dx, *dy)?,
        LayerEdit::ReplaceChannel { channel, samples } => {
            let depth = file.header.depth;
            replace_channel(
                &mut file.layers_mut()[at],
                *channel,
                samples,
                depth,
                version,
            )?
        }
    }
    if let (Some((unpadded, true)), Some(info)) = (before, file.layer_info.as_mut()) {
        if info.unpadded_len(version)? != unpadded {
            info.pad_to(version, 4)?;
        }
    }
    Ok(())
}

/// Reads `bytes`, applies `edit` to the layer whose ID is `layer_id`, and writes the file.
pub fn edit_bytes(bytes: &[u8], layer_id: u32, edit: &LayerEdit) -> Result<Vec<u8>, EditError> {
    let mut file = PsdFile::from_bytes(bytes)?;
    apply(&mut file, layer_id, edit)?;
    Ok(file.to_bytes()?)
}

fn rename(record: &mut LayerRecord, name: &str) {
    record.name = legacy_name(name);
    let luni = TaggedBlock::unicode_name(name);
    match record.block_mut(b"luni") {
        Some(b) => {
            b.data = luni.data;
            b.padding = None;
        }
        None => record.blocks.push(luni),
    }
}

fn set_blend(record: &mut LayerRecord, mode: BlendMode) {
    record.blend_mode = mode;
    if is_group(record) {
        for key in [b"lsct", b"lsdk"] {
            if let Some(b) = record.block_mut(key) {
                if b.data.len() >= 12 && &b.data[4..8] == b"8BIM" {
                    b.data[8..12].copy_from_slice(&mode.key());
                }
            }
        }
    }
}

fn reorder(file: &mut PsdFile, at: usize, raise: bool) -> Result<(), EditError> {
    let tree = file.layer_tree();
    let (siblings, place) =
        siblings_of(&tree, at).ok_or(EditError::Unsupported("the layer is not in the tree"))?;
    // Siblings are bottom first: raising moves past the next one, lowering past the one before.
    let other = if raise {
        siblings.get(place + 1)
    } else {
        place.checked_sub(1).and_then(|p| siblings.get(p))
    }
    .ok_or(EditError::Unsupported("no sibling on that side"))?;
    let me = span(&siblings[place])?;
    let them = span(other)?;
    let (low, high) = if raise { (me, them) } else { (them, me) };
    if low.1 + 1 != high.0 {
        return Err(EditError::Unsupported(
            "the siblings are not next to each other",
        ));
    }
    let n = file.layers().len();
    // perm[new] = old: the higher span's records first, then the lower's.
    let mut perm: Vec<usize> = (0..n).collect();
    let moved: Vec<usize> = (high.0..=high.1).chain(low.0..=low.1).collect();
    perm[low.0..=high.1].copy_from_slice(&moved);
    let old = std::mem::take(file.layers_mut());
    let mut slots: Vec<Option<LayerRecord>> = old.into_iter().map(Some).collect();
    let reordered = perm
        .iter()
        .map(|&i| {
            slots[i]
                .take()
                .expect("a permutation takes each record once")
        })
        .collect();
    *file.layers_mut() = reordered;
    for r in &mut file.resources {
        for (id, width) in PER_LAYER_RESOURCES {
            if r.id == id && r.data.len() == n * width {
                let data = perm
                    .iter()
                    .flat_map(|&i| r.data[i * width..(i + 1) * width].to_vec())
                    .collect();
                r.data = data;
            }
        }
    }
    Ok(())
}

fn offset(record: &mut LayerRecord, dx: i32, dy: i32) -> Result<(), EditError> {
    if is_group(record) {
        return Err(EditError::Unsupported(
            "a group: moving it moves the layers in it",
        ));
    }
    if record.rect.is_empty() {
        return Err(EditError::Unsupported("an empty layer: no pixels to move"));
    }
    if let Some(key) = first_of(record, &POSITIONED_KEYS) {
        return Err(EditError::UnsupportedBlock(
            "the layer's position is also in a descriptor",
            key,
        ));
    }
    // The effects' reference point: two doubles, horizontal then vertical, in the document's
    // coordinates; it moves with the layer.
    let mut fxrp = None;
    if let Some(b) = record.block(b"fxrp") {
        if b.data.len() != 16 {
            return Err(EditError::UnsupportedBlock(
                "a reference point that isn't two doubles",
                *b"fxrp",
            ));
        }
        let x = f64::from_be_bytes(b.data[0..8].try_into().expect("8 bytes")) + f64::from(dx);
        let y = f64::from_be_bytes(b.data[8..16].try_into().expect("8 bytes")) + f64::from(dy);
        let mut data = x.to_be_bytes().to_vec();
        data.extend(y.to_be_bytes());
        fxrp = Some(data);
    }
    let shift = |r: &mut photocraft_psd::Rect| -> Result<(), EditError> {
        let moved = (
            r.top.checked_add(dy),
            r.left.checked_add(dx),
            r.bottom.checked_add(dy),
            r.right.checked_add(dx),
        );
        match moved {
            (Some(t), Some(l), Some(b), Some(rt)) => {
                *r = photocraft_psd::Rect {
                    top: t,
                    left: l,
                    bottom: b,
                    right: rt,
                };
                Ok(())
            }
            _ => Err(EditError::Unsupported("the moved bounds overflow")),
        }
    };
    let mut rect = record.rect;
    shift(&mut rect)?;
    let mut mask = record.mask.clone();
    match &mut mask {
        MaskData::None => {}
        MaskData::Mask(m) => {
            shift(&mut m.rect)?;
            if let Some(real) = m.real.as_mut() {
                shift(&mut real.rect)?;
            }
        }
        MaskData::Raw(_) => {
            return Err(EditError::Unsupported(
                "a mask the reader keeps raw: its rectangle can't be moved",
            ))
        }
    }
    record.rect = rect;
    record.mask = mask;
    if let (Some(data), Some(b)) = (fxrp, record.block_mut(b"fxrp")) {
        b.data = data;
    }
    Ok(())
}

fn replace_channel(
    record: &mut LayerRecord,
    channel: i16,
    samples: &[u8],
    depth: u16,
    version: photocraft_psd::Version,
) -> Result<(), EditError> {
    if is_group(record) {
        return Err(EditError::Unsupported("a group has no pixels of its own"));
    }
    if let Some(key) = first_of(record, &DERIVED_PIXEL_KEYS) {
        return Err(EditError::UnsupportedBlock(
            "derived pixels (text, smart object, shape, fill or adjustment)",
            key,
        ));
    }
    let (w, h) = record.channel_rect(channel).size()?;
    if w == 0 || h == 0 {
        return Err(EditError::Unsupported(
            "an empty layer: no pixels to replace",
        ));
    }
    let ch = record
        .channels
        .iter_mut()
        .find(|c| c.id == channel)
        .ok_or(EditError::Unsupported("the layer has no such channel"))?;
    let compression = ch
        .compression
        .ok_or(EditError::Unsupported("the channel stores no data"))?;
    let mut new = ch.clone();
    new.set_decoded(compression, samples, w, h, depth, version)?;
    *ch = new;
    Ok(())
}

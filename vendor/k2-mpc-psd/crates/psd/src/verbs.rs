//! The layer verbs: the kit's blob verbs ([`k2_mpc_base::session::BlobVerb`]) of [`crate::PsdPack`].
//!
//! Each verb names one layer by its address in the version's structure index: its key
//! (`@lyid:N`, the file's own layer ID) or that ID. A layer whose ID is missing, or held by
//! another layer too, has a key the kit minted: the verbs refuse it (`PSD-E002`), as they address
//! layers by their own ID only.
//!
//! | verb | arguments | word |
//! |---|---|---|
//! | `layer hide` | `ADDR` | `hidden` |
//! | `layer unhide` | `ADDR` | `shown` |
//! | `layer rename` | `ADDR NAME` | `renamed` |
//! | `layer opacity` | `ADDR 0-255\|N%` | `set` |
//! | `layer blend` | `ADDR MODE` (a name, `multiply`, or its four-letter key) | `set` |
//! | `layer raise` | `ADDR` (above the sibling over it) | `raised` |
//! | `layer lower` | `ADDR` (below the sibling under it) | `lowered` |
//! | `layer reorder` | `ADDR --top\|--bottom\|--above SIB\|--below SIB` | `reordered` |
//! | `layer move` | `ADDR --by DX,DY` | `moved` |
//! | `layer pixels` | `ADDR (--channel ID --samples B64)...\|--rgb B64\|--rgba B64` | `replaced` |
//!
//! **How a verb runs** (the kit's path: `docs/SESSIONS.md` in the kit, "Verbs on a blob doc"):
//! the kit hands the verb the whole version and its index; the verb resolves the layer in the
//! index, reads the whole file with the vendored full reader, makes its edits through
//! [`crate::edit`] (the path the round-trip gate tests), writes the whole file with the vendored
//! writer, and returns the bytes that differ from the version as the kit's plan (one range: the
//! output from its first differing byte to its last). The kit applies the plan over its own copy
//! of the version, reads the output with this pack's index, refuses it if a layer changed that
//! the verb didn't declare (`MPC-E726`), and stores it as a **new version** by the caller. The
//! version read is never changed. Every edit verb is `VerbMerge::Lease`: the pack has no
//! three-way merge of PSD bytes, so a verb runs only while its caller holds the file's lease (one
//! writer at a time; [`crate::command::run`] takes it for the call).
//!
//! **What a verb reads and writes** ([`CallEffect`]): it writes its layer and, for an order
//! change, each sibling it moves past (the index may see either one as moved); it reads what it
//! writes, and the sibling an `--above` or `--below` names. A call made on an older version is
//! held when a save since changed any of them ([`crate::command`]).
//!
//! **Pixels** are replaced per channel: `--channel ID --samples B64` gives one channel's samples
//! (planar, one row after another, big-endian at the file's depth, the size of the channel's
//! rectangle: `layer show` gives a layer's bounds), base64 ([`base64`]). `--rgb B64` and
//! `--rgba B64` give the layer's pixels interleaved (8-bit RGB files only), split into its colour
//! channels and, with `--rgba`, its transparency. The samples replace what the channel stores,
//! encoded with the channel's own compression. One call replaces at most [`PIXEL_CHANNELS_MAX`]
//! channels.
//!
//! **Known limit: the composite.** A PSD file carries a flattened preview of the whole image (the
//! image data section). The verbs don't render it again, so after a visible change (a layer
//! hidden, moved, recoloured) the preview shows the image as it was until an app that renders
//! layers saves the file. The layers themselves are right.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;

use k2_mpc_base::errors::{ErrorEntry, Value};
use k2_mpc_base::index::IndexView;
use k2_mpc_base::parity::PersonAction;
use k2_mpc_base::session::{
    BlobPlan, BlobVerb, BlobVerbCtx, BlobVerbOut, BlobVerbRefused, VerbInput, VerbMerge,
};
use photocraft_psd::{BlendMode, ColorMode, PsdFile, SectionType};

use crate::edit::{self, EditError, LayerEdit};
use crate::mutant;

// ---------------------------------------------------------------------------------------------
// refusals
// ---------------------------------------------------------------------------------------------

/// The verbs' own refusals (`PSD-E…`), with what to do next.
pub static PSD_ERRORS: &[ErrorEntry] = &[
    ErrorEntry::pack(
        "PSD-E001",
        "layer_not_found",
        4,
        "no layer has this address in this version",
        "List the layers with layer list, and address one by its key (@lyid:N).",
    ),
    ErrorEntry::pack(
        "PSD-E002",
        "layer_without_own_id",
        2,
        "the layer has no layer ID of its own (it has none, or another layer has the same one)",
        "Verbs address layers by their own layer ID: make this change in the app that made the \
         file.",
    ),
    ErrorEntry::pack(
        "PSD-E003",
        "edit_unsupported",
        2,
        "the edit doesn't apply to this layer",
        "Make this change in the app that made the file; the reason says what stops the verb.",
    ),
    ErrorEntry::pack(
        "PSD-E004",
        "file_unreadable",
        2,
        "the file can't be read or written in full",
        "The file stays as it is: save it again in the app that made it.",
    ),
    ErrorEntry::pack(
        "PSD-E005",
        "pixels_mismatch",
        2,
        "the samples don't fit the layer",
        "Give one sample per pixel of the channel's rectangle at the file's depth (layer show \
         gives a layer's bounds); --rgb and --rgba take 8-bit RGB files only.",
    ),
];

const NOT_FOUND: usize = 0;
const NO_OWN_ID: usize = 1;
const UNSUPPORTED: usize = 2;
const UNREADABLE: usize = 3;
const PIXELS: usize = 4;

fn refuse(i: usize, why: impl Into<String>) -> BlobVerbRefused {
    let e = &PSD_ERRORS[i];
    BlobVerbRefused::pack(e, why, e.next)
}

fn refused(e: EditError) -> BlobVerbRefused {
    match e {
        EditError::NoLayer(id) => refuse(NOT_FOUND, format!("no layer has ID {id}")),
        EditError::AmbiguousLayer(id) => {
            refuse(NO_OWN_ID, format!("more than one layer has ID {id}"))
        }
        e @ (EditError::Unsupported(_) | EditError::UnsupportedBlock(..)) => {
            refuse(UNSUPPORTED, e.to_string())
        }
        EditError::Codec(e) => refuse(UNREADABLE, format!("the writer refused: {e}")),
    }
}

// ---------------------------------------------------------------------------------------------
// the verbs
// ---------------------------------------------------------------------------------------------

/// One layer verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// `layer hide`.
    Hide,
    /// `layer unhide`.
    Unhide,
    /// `layer rename`.
    Rename,
    /// `layer opacity`.
    Opacity,
    /// `layer blend`.
    Blend,
    /// `layer raise`.
    Raise,
    /// `layer lower`.
    Lower,
    /// `layer reorder`.
    Reorder,
    /// `layer move`.
    Move,
    /// `layer pixels`.
    Pixels,
}

impl Verb {
    /// Every verb, in the order the kit lists them.
    pub const ALL: [Verb; 10] = [
        Verb::Hide,
        Verb::Unhide,
        Verb::Rename,
        Verb::Opacity,
        Verb::Blend,
        Verb::Raise,
        Verb::Lower,
        Verb::Reorder,
        Verb::Move,
        Verb::Pixels,
    ];

    /// Its name: two words, `layer hide`.
    pub const fn name(self) -> &'static str {
        match self {
            Verb::Hide => "layer hide",
            Verb::Unhide => "layer unhide",
            Verb::Rename => "layer rename",
            Verb::Opacity => "layer opacity",
            Verb::Blend => "layer blend",
            Verb::Raise => "layer raise",
            Verb::Lower => "layer lower",
            Verb::Reorder => "layer reorder",
            Verb::Move => "layer move",
            Verb::Pixels => "layer pixels",
        }
    }

    /// Its past-tense word for results.
    pub const fn word(self) -> &'static str {
        match self {
            Verb::Hide => "hidden",
            Verb::Unhide => "shown",
            Verb::Rename => "renamed",
            Verb::Opacity | Verb::Blend => "set",
            Verb::Raise => "raised",
            Verb::Lower => "lowered",
            Verb::Reorder => "reordered",
            Verb::Move => "moved",
            Verb::Pixels => "replaced",
        }
    }

    /// The verb `name` names (`layer hide`).
    pub fn of(name: &str) -> Option<Verb> {
        Verb::ALL.into_iter().find(|v| v.name() == name)
    }

    /// The verb `argv` starts with, and its arguments.
    pub fn split(argv: &[String]) -> Option<(Verb, &[String])> {
        let (a, b) = (argv.first()?, argv.get(1)?);
        Some((Verb::of(&format!("{a} {b}"))?, &argv[2..]))
    }
}

const EDIT: &[PersonAction] = &[PersonAction::Rewrite];
const EXITS: &[u8] = &[0, 2, 4];

macro_rules! edit_verbs {
    ($($f:ident => $verb:expr, $usage:literal;)*) => {
        $(
            fn $f(
                ctx: &BlobVerbCtx<'_>,
                src: &mut dyn Read,
                args: &[String],
            ) -> Result<BlobVerbOut, BlobVerbRefused> {
                run_verb(ctx, src, args, $verb)
            }
        )*
        /// Every verb the pack gives its blob docs, as the kit lists them.
        pub static VERB_SET: &[BlobVerb] = &[
            $(BlobVerb::edit($verb.name(), $usage, EDIT, VerbMerge::Lease, VerbInput::Whole, $f)
                .with_word($verb.word())
                .with_exits(EXITS),)*
        ];
    };
}

edit_verbs! {
    v_hide => Verb::Hide, "ADDR (the layer, by its key @lyid:N or its layer ID)";
    v_unhide => Verb::Unhide, "ADDR";
    v_rename => Verb::Rename, "ADDR NAME";
    v_opacity => Verb::Opacity, "ADDR 0-255|N% (N from 0 to 100)";
    v_blend => Verb::Blend, "ADDR MODE (normal, multiply, screen, overlay, ... or a four-letter key; pass-through for a group)";
    v_raise => Verb::Raise, "ADDR (above the sibling over it)";
    v_lower => Verb::Lower, "ADDR (below the sibling under it)";
    v_reorder => Verb::Reorder, "ADDR --top|--bottom|--above SIB|--below SIB (SIB: a sibling's address)";
    v_move => Verb::Move, "ADDR --by DX,DY (pixels; text, smart-object, vector, group and artboard layers refuse)";
    v_pixels => Verb::Pixels, "ADDR (--channel ID --samples B64)... | --rgb B64 | --rgba B64 (planar samples per channel at the file's depth, or 8-bit RGB interleaved; base64)";
}

/// The blend modes by name (lowercase, words joined by `-`).
const BLEND_NAMES: &[(&str, BlendMode)] = &[
    ("pass-through", BlendMode::PassThrough),
    ("normal", BlendMode::Normal),
    ("dissolve", BlendMode::Dissolve),
    ("darken", BlendMode::Darken),
    ("multiply", BlendMode::Multiply),
    ("color-burn", BlendMode::ColorBurn),
    ("linear-burn", BlendMode::LinearBurn),
    ("darker-color", BlendMode::DarkerColor),
    ("lighten", BlendMode::Lighten),
    ("screen", BlendMode::Screen),
    ("color-dodge", BlendMode::ColorDodge),
    ("linear-dodge", BlendMode::LinearDodge),
    ("lighter-color", BlendMode::LighterColor),
    ("overlay", BlendMode::Overlay),
    ("soft-light", BlendMode::SoftLight),
    ("hard-light", BlendMode::HardLight),
    ("vivid-light", BlendMode::VividLight),
    ("linear-light", BlendMode::LinearLight),
    ("pin-light", BlendMode::PinLight),
    ("hard-mix", BlendMode::HardMix),
    ("difference", BlendMode::Difference),
    ("exclusion", BlendMode::Exclusion),
    ("subtract", BlendMode::Subtract),
    ("divide", BlendMode::Divide),
    ("hue", BlendMode::Hue),
    ("saturation", BlendMode::Saturation),
    ("color", BlendMode::Color),
    ("luminosity", BlendMode::Luminosity),
];

/// A blend mode's name for the verbs ([`Verb::Blend`]); a mode with no name, its four-letter
/// key.
pub fn blend_name(mode: BlendMode) -> String {
    match BLEND_NAMES.iter().find(|(_, m)| *m == mode) {
        Some((n, _)) => (*n).to_owned(),
        None => String::from_utf8_lossy(&mode.key()).into_owned(),
    }
}

fn blend_of(s: &str) -> Option<BlendMode> {
    if let Some((_, m)) = BLEND_NAMES.iter().find(|(n, _)| *n == s) {
        return Some(*m);
    }
    let key: [u8; 4] = s.as_bytes().try_into().ok()?;
    match BlendMode::from_key(key) {
        BlendMode::Unknown(_) => None,
        m => Some(m),
    }
}

// ---------------------------------------------------------------------------------------------
// arguments
// ---------------------------------------------------------------------------------------------

/// Where `layer reorder` puts the layer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum To {
    Top,
    Bottom,
    Above(String),
    Below(String),
}

/// What a call does to its layer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Visible(bool),
    Rename(String),
    Opacity(u8),
    Blend(BlendMode),
    Raise,
    Lower,
    Reorder(To),
    Move(i32, i32),
    Channels(Vec<(i16, Vec<u8>)>),
    Interleaved { alpha: bool, data: Vec<u8> },
}

/// A parsed call: its verb, its layer's address and what it does.
#[derive(Debug, Clone)]
struct Call {
    verb: Verb,
    addr: String,
    op: Op,
}

fn usage(verb: Verb, msg: impl std::fmt::Display) -> BlobVerbRefused {
    BlobVerbRefused::usage(format!("{}: {msg}", verb.name()))
}

/// The positional arguments and the options of `args`: everything after `--` is positional.
/// The most channels one `layer pixels` call replaces: a layer holds at most the format's 56 image
/// channels and its three others (transparency, the user mask, the real user mask). It bounds
/// a call's arguments, and so its verb log (`command::logged_argv`).
pub const PIXEL_CHANNELS_MAX: usize = 59;

fn split_args(args: &[String]) -> (Vec<String>, Vec<String>) {
    let mut pos = Vec::new();
    let mut opts = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            pos.extend(it.cloned());
            break;
        }
        if a.starts_with("--") && a.len() > 2 {
            opts.push(a.clone());
        } else {
            pos.push(a.clone());
        }
    }
    (pos, opts)
}

fn parse(verb: Verb, args: &[String]) -> Result<Call, BlobVerbRefused> {
    // the options that take a value, with it
    let mut rest: Vec<String> = Vec::new();
    let mut valued: Vec<(String, String)> = Vec::new();
    let mut flags: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => {
                rest.push(a.clone());
                rest.extend(it.by_ref().cloned());
            }
            "--by" | "--channel" | "--samples" | "--rgb" | "--rgba" | "--above" | "--below" => {
                let v = it
                    .next()
                    .ok_or_else(|| usage(verb, format!("{a} needs a value")))?;
                valued.push((a.clone(), v.clone()));
            }
            "--top" | "--bottom" => flags.push(a.clone()),
            _ => rest.push(a.clone()),
        }
    }
    let (pos, unknown) = split_args(&rest);
    if let Some(u) = unknown.first() {
        return Err(usage(verb, format!("unknown option {u}")));
    }
    let mut pos = pos.into_iter();
    let addr = pos
        .next()
        .ok_or_else(|| usage(verb, "the layer's address is missing"))?;
    let extra: Vec<String> = pos.collect();
    let no_options = |what: &str| -> Result<(), BlobVerbRefused> {
        if !valued.is_empty() || !flags.is_empty() {
            return Err(usage(verb, format!("takes {what}, no options")));
        }
        Ok(())
    };
    let one = |what: &str| -> Result<String, BlobVerbRefused> {
        match extra.as_slice() {
            [v] => Ok(v.clone()),
            [] => Err(usage(verb, format!("{what} is missing"))),
            _ => Err(usage(verb, format!("one {what}, after the address"))),
        }
    };
    let none = || -> Result<(), BlobVerbRefused> {
        match extra.first() {
            Some(x) => Err(usage(verb, format!("unexpected argument {x:?}"))),
            None => Ok(()),
        }
    };
    let op = match verb {
        Verb::Hide | Verb::Unhide => {
            no_options("the address only")?;
            none()?;
            Op::Visible(verb == Verb::Unhide)
        }
        Verb::Raise | Verb::Lower => {
            no_options("the address only")?;
            none()?;
            if verb == Verb::Raise {
                Op::Raise
            } else {
                Op::Lower
            }
        }
        Verb::Rename => {
            no_options("the address and the new name")?;
            let name = one("the new name")?;
            if name.is_empty() {
                return Err(usage(verb, "the new name is empty"));
            }
            if name.chars().count() > 255 {
                return Err(usage(verb, "the new name is over 255 characters"));
            }
            Op::Rename(name)
        }
        Verb::Opacity => {
            no_options("the address and the opacity")?;
            let v = one("the opacity")?;
            let bad = || {
                usage(
                    verb,
                    format!("{v:?}: an opacity is 0 to 255, or 0% to 100%"),
                )
            };
            let o = match v.strip_suffix('%') {
                Some(p) => {
                    let p: u32 = p.parse().map_err(|_| bad())?;
                    if p > 100 {
                        return Err(bad());
                    }
                    u8::try_from((p * 255 + 50) / 100).map_err(|_| bad())?
                }
                None => v.parse::<u8>().map_err(|_| bad())?,
            };
            Op::Opacity(o)
        }
        Verb::Blend => {
            no_options("the address and the mode")?;
            let v = one("the blend mode")?;
            let m = blend_of(&v)
                .ok_or_else(|| usage(verb, format!("{v:?} is no blend mode this pack knows")))?;
            Op::Blend(m)
        }
        Verb::Reorder => {
            none()?;
            let mut to = Vec::new();
            for f in &flags {
                to.push(if f == "--top" { To::Top } else { To::Bottom });
            }
            for (k, v) in &valued {
                match k.as_str() {
                    "--above" => to.push(To::Above(v.clone())),
                    "--below" => to.push(To::Below(v.clone())),
                    _ => return Err(usage(verb, format!("unknown option {k}"))),
                }
            }
            match to.len() {
                1 => Op::Reorder(to.remove(0)),
                _ => {
                    return Err(usage(
                        verb,
                        "one of --top, --bottom, --above SIB and --below SIB",
                    ))
                }
            }
        }
        Verb::Move => {
            none()?;
            if !flags.is_empty() || valued.len() != 1 || valued[0].0 != "--by" {
                return Err(usage(verb, "takes --by DX,DY"));
            }
            let v = &valued[0].1;
            let bad = || {
                usage(
                    verb,
                    format!("--by {v:?}: two whole numbers of pixels, DX,DY"),
                )
            };
            let (x, y) = v.split_once(',').ok_or_else(bad)?;
            let dx: i32 = x.trim().parse().map_err(|_| bad())?;
            let dy: i32 = y.trim().parse().map_err(|_| bad())?;
            Op::Move(dx, dy)
        }
        Verb::Pixels => {
            none()?;
            if !flags.is_empty() {
                return Err(usage(verb, "--top and --bottom are reorder's"));
            }
            let mut channels: Vec<(i16, Vec<u8>)> = Vec::new();
            let mut inter: Option<(bool, Vec<u8>)> = None;
            let mut pending: Option<i16> = None;
            for (k, v) in &valued {
                match k.as_str() {
                    "--channel" => {
                        if pending.is_some() {
                            return Err(usage(verb, "each --channel needs its --samples"));
                        }
                        let id: i16 = v.parse().map_err(|_| {
                            usage(
                                verb,
                                format!("--channel {v:?}: a channel ID (0 and up, -1, -2, -3)"),
                            )
                        })?;
                        if channels.iter().any(|(c, _)| *c == id) {
                            return Err(usage(verb, format!("channel {id} twice")));
                        }
                        if channels.len() == PIXEL_CHANNELS_MAX {
                            return Err(usage(
                                verb,
                                format!("at most {PIXEL_CHANNELS_MAX} channels in one call"),
                            ));
                        }
                        pending = Some(id);
                    }
                    "--samples" => {
                        let id = pending
                            .take()
                            .ok_or_else(|| usage(verb, "--samples follows its --channel"))?;
                        let data = base64_decode(v)
                            .ok_or_else(|| usage(verb, format!("channel {id}: not base64")))?;
                        channels.push((id, data));
                    }
                    "--rgb" | "--rgba" => {
                        if inter.is_some() {
                            return Err(usage(verb, "one of --rgb and --rgba"));
                        }
                        let data = base64_decode(v)
                            .ok_or_else(|| usage(verb, format!("{k}: not base64")))?;
                        inter = Some((k == "--rgba", data));
                    }
                    _ => return Err(usage(verb, format!("unknown option {k}"))),
                }
            }
            if pending.is_some() {
                return Err(usage(verb, "each --channel needs its --samples"));
            }
            match (channels.is_empty(), inter) {
                (false, None) => Op::Channels(channels),
                (true, Some((alpha, data))) => Op::Interleaved { alpha, data },
                _ => return Err(usage(
                    verb,
                    "either --channel ID --samples B64 (one or more) or one of --rgb and --rgba",
                )),
            }
        }
    };
    Ok(Call { verb, addr, op })
}

// ---------------------------------------------------------------------------------------------
// the layout: where each layer sits, from a version's index
// ---------------------------------------------------------------------------------------------

/// Where each layer of a version sits, from its structure index: its key, its parent and its
/// siblings, top to bottom.
#[derive(Debug, Clone)]
pub struct Layout {
    keys: Vec<String>,
    native: Vec<Option<String>>,
    parent: Vec<Option<usize>>,
    kids: BTreeMap<Option<usize>, Vec<usize>>,
}

impl Layout {
    /// The layout of `view`.
    pub fn of(view: &IndexView) -> Layout {
        let by_key: HashMap<&str, usize> = view
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.key.as_str(), i))
            .collect();
        let parent: Vec<Option<usize>> = view
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                n.parent
                    .as_ref()
                    .and_then(|p| by_key.get(p.as_str()).copied())
                    .filter(|&p| p < i)
            })
            .collect();
        let mut kids: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        for (i, p) in parent.iter().enumerate() {
            kids.entry(*p).or_default().push(i);
        }
        for v in kids.values_mut() {
            v.sort_by_key(|&i| (view.nodes[i].order, i));
        }
        Layout {
            keys: view
                .nodes
                .iter()
                .map(|n| n.key.as_str().to_owned())
                .collect(),
            native: view
                .nodes
                .iter()
                .map(|n| n.native.as_ref().map(|k| k.as_str().to_owned()))
                .collect(),
            parent,
            kids,
        }
    }

    /// The node `addr` names: by its key, else by the file's own ID (`@lyid:N`, or `N`).
    fn resolve(&self, addr: &str) -> Result<usize, BlobVerbRefused> {
        if let Some(i) = self.keys.iter().position(|k| k == addr) {
            return Ok(i);
        }
        let native = if addr.bytes().all(|b| b.is_ascii_digit()) && !addr.is_empty() {
            format!("@lyid:{addr}")
        } else {
            addr.to_owned()
        };
        if let Some(i) = self.keys.iter().position(|k| *k == native) {
            return Ok(i);
        }
        let hits: Vec<usize> = (0..self.keys.len())
            .filter(|&i| self.native[i].as_deref() == Some(native.as_str()))
            .collect();
        match hits.as_slice() {
            [] => Err(refuse(NOT_FOUND, format!("no layer is {addr}"))),
            [i] => Ok(*i),
            _ => Err(refuse(
                NO_OWN_ID,
                format!("{} layers have the ID {native}", hits.len()),
            )),
        }
    }

    /// The layer ID of node `i`'s key: `None` for a key the kit minted.
    fn lyid(&self, i: usize) -> Option<u32> {
        self.keys[i].strip_prefix("@lyid:")?.parse().ok()
    }

    fn siblings(&self, i: usize) -> (&[usize], usize) {
        let sibs = self
            .kids
            .get(&self.parent[i])
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let at = sibs.iter().position(|&x| x == i).unwrap_or(0);
        (sibs, at)
    }

    /// Moves node `i` to place `to` among its siblings.
    fn move_to(&mut self, i: usize, to: usize) {
        if let Some(sibs) = self.kids.get_mut(&self.parent[i]) {
            if let Some(at) = sibs.iter().position(|&x| x == i) {
                sibs.remove(at);
                sibs.insert(to.min(sibs.len()), i);
            }
        }
    }

    /// Node `i` and its ancestors' keys, `i`'s first.
    fn lineage(&self, i: usize) -> Vec<&str> {
        let mut out = vec![self.keys[i].as_str()];
        let mut cur = self.parent[i];
        while let Some(p) = cur {
            out.push(self.keys[p].as_str());
            cur = self.parent[p];
        }
        out
    }

    /// The keys of the layers that hold `key` (its groups, nearest first), `None` when no node
    /// has that key.
    pub fn ancestors(&self, key: &str) -> Option<Vec<String>> {
        let i = self.keys.iter().position(|k| k == key)?;
        Some(
            self.lineage(i)
                .into_iter()
                .skip(1)
                .map(str::to_owned)
                .collect(),
        )
    }
}

/// How a reorder moves its layer: up or down this many places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Steps {
    None,
    Up(usize),
    Down(usize),
}

/// What one call reads and writes in one version, by node key ([`effects`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CallEffect {
    /// The verb's name, or the call's first words when they name no verb.
    pub verb: String,
    /// The layer the call addresses (its key; the address as given when it names nothing).
    pub target: String,
    /// The layers it reads: what it writes, and the sibling an `--above` or `--below` names.
    pub reads: BTreeSet<String>,
    /// The layers it writes: its layer and, for an order change, each sibling it moves past.
    pub writes: BTreeSet<String>,
    /// The address named a layer with its own ID in this version, and the call parsed.
    pub found: bool,
}

/// A resolved call: its layer and how it moves.
struct Resolved {
    lyid: u32,
    steps: Steps,
    effect: CallEffect,
}

/// Resolves `call` in `layout`, and moves the layer there when the call reorders it.
fn resolve(layout: &mut Layout, call: &Call) -> Result<Resolved, BlobVerbRefused> {
    let i = layout.resolve(&call.addr)?;
    let lyid = layout.lyid(i).ok_or_else(|| {
        refuse(
            NO_OWN_ID,
            format!(
                "{} has a key the kit minted: its layer ID is missing or shared",
                layout.keys[i]
            ),
        )
    })?;
    let (sibs, at) = layout.siblings(i);
    let sibs = sibs.to_vec();
    let mut passed: Vec<usize> = Vec::new();
    let mut reads_also: Vec<usize> = Vec::new();
    let steps = match &call.op {
        Op::Raise => {
            if at == 0 {
                return Err(refuse(UNSUPPORTED, "no sibling above it"));
            }
            passed.push(sibs[at - 1]);
            Steps::Up(1)
        }
        Op::Lower => {
            if at + 1 >= sibs.len() {
                return Err(refuse(UNSUPPORTED, "no sibling below it"));
            }
            passed.push(sibs[at + 1]);
            Steps::Down(1)
        }
        Op::Reorder(to) => {
            let (j, above) = match to {
                To::Top => {
                    passed.extend_from_slice(&sibs[..at]);
                    (None, true)
                }
                To::Bottom => {
                    passed.extend_from_slice(&sibs[at + 1..]);
                    (None, false)
                }
                To::Above(s) | To::Below(s) => {
                    let s = layout.resolve(s)?;
                    if s == i {
                        return Err(usage(call.verb, "a layer can't move next to itself"));
                    }
                    let j = sibs.iter().position(|&x| x == s).ok_or_else(|| {
                        refuse(
                            UNSUPPORTED,
                            format!("{} is not a sibling of {}", layout.keys[s], layout.keys[i]),
                        )
                    })?;
                    reads_also.push(s);
                    (Some(j), matches!(to, To::Above(_)))
                }
            };
            match j {
                None if above => Steps::Up(at),
                None => Steps::Down(sibs.len() - 1 - at),
                Some(j) if above && j < at => {
                    passed.extend_from_slice(&sibs[j..at]);
                    Steps::Up(at - j)
                }
                Some(j) if above => {
                    passed.extend_from_slice(&sibs[at + 1..j]);
                    Steps::Down(j - 1 - at)
                }
                Some(j) if j > at => {
                    passed.extend_from_slice(&sibs[at + 1..=j]);
                    Steps::Down(j - at)
                }
                Some(j) => {
                    passed.extend_from_slice(&sibs[j + 1..at]);
                    Steps::Up(at - j - 1)
                }
            }
        }
        _ => Steps::None,
    };
    let steps = match steps {
        Steps::Up(0) | Steps::Down(0) => Steps::None,
        s => s,
    };
    let mut writes: BTreeSet<String> = BTreeSet::new();
    writes.insert(layout.keys[i].clone());
    for p in &passed {
        writes.insert(layout.keys[*p].clone());
    }
    let mut reads = writes.clone();
    for r in &reads_also {
        reads.insert(layout.keys[*r].clone());
    }
    match steps {
        Steps::Up(n) => layout.move_to(i, at - n),
        Steps::Down(n) => layout.move_to(i, at + n),
        Steps::None => {}
    }
    Ok(Resolved {
        lyid,
        steps,
        effect: CallEffect {
            verb: call.verb.name().to_owned(),
            target: layout.keys[i].clone(),
            reads,
            writes,
            found: true,
        },
    })
}

/// What each of `calls` (each a verb's words and its arguments, as `run_tool` takes them) reads
/// and writes in the version `view` indexes, in order, each after the order changes of the
/// calls before it (a batch's stage). A call that doesn't parse or resolve still names its
/// address, read and written as given, so a check against it errs on the side of a conflict.
pub fn effects(view: &IndexView, calls: &[Vec<String>]) -> Vec<CallEffect> {
    let mut layout = Layout::of(view);
    calls
        .iter()
        .map(|argv| {
            let as_given = |verb: String, addr: Option<&String>| {
                let a = addr.cloned().unwrap_or_default();
                CallEffect {
                    verb,
                    target: a.clone(),
                    reads: [a.clone()].into(),
                    writes: [a].into(),
                    found: false,
                }
            };
            let Some((verb, args)) = Verb::split(argv) else {
                return as_given(
                    argv.iter().take(2).cloned().collect::<Vec<_>>().join(" "),
                    argv.get(2),
                );
            };
            match parse(verb, args).and_then(|c| resolve(&mut layout, &c)) {
                Ok(r) => r.effect,
                Err(_) => as_given(verb.name().to_owned(), args.first()),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// the run
// ---------------------------------------------------------------------------------------------

/// The one range that turns `old` into `new`: from the first byte they differ at to the last
/// (none when they are the same).
pub fn plan_of(old: &[u8], new: &[u8]) -> BlobPlan {
    if old == new {
        return BlobPlan::new();
    }
    let p = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - p;
    let s = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    BlobPlan::new().span(
        p as u64,
        (old.len() - p - s) as u64,
        new[p..new.len() - s].to_vec(),
    )
}

/// The bytes per sample at `depth`.
fn sample_bytes(depth: u16) -> Option<usize> {
    match depth {
        8 => Some(1),
        16 => Some(2),
        32 => Some(4),
        _ => None,
    }
}

/// The pixel edits' own refusals, before the samples are measured: a group has no pixels of its
/// own, and a layer whose pixels derive from other data can't take new ones.
fn pixels_apply(rec: &photocraft_psd::LayerRecord) -> Result<(), BlobVerbRefused> {
    if matches!(
        rec.section_type(),
        SectionType::OpenFolder | SectionType::ClosedFolder
    ) {
        return Err(refused(EditError::Unsupported(
            "a group has no pixels of its own",
        )));
    }
    if let Some(b) = rec
        .blocks
        .iter()
        .find(|b| edit::DERIVED_PIXEL_KEYS.contains(&&b.key))
    {
        return Err(refused(EditError::UnsupportedBlock(
            "derived pixels (text, smart object, shape, fill or adjustment)",
            b.key,
        )));
    }
    Ok(())
}

/// The edits `call` makes to its layer in `file` (`r` its resolution).
fn edits_of(file: &PsdFile, call: &Call, r: &Resolved) -> Result<Vec<LayerEdit>, BlobVerbRefused> {
    let one = |e: LayerEdit| Ok(vec![e]);
    match &call.op {
        Op::Visible(v) => one(LayerEdit::SetVisible(*v)),
        Op::Rename(n) => one(LayerEdit::Rename(n.clone())),
        Op::Opacity(o) => one(LayerEdit::SetOpacity(*o)),
        Op::Blend(m) => {
            let at = edit::layer_index(file, r.lyid).map_err(refused)?;
            let group = matches!(
                file.layers()[at].section_type(),
                SectionType::OpenFolder | SectionType::ClosedFolder
            );
            if *m == BlendMode::PassThrough && !group {
                return Err(refuse(UNSUPPORTED, "pass-through is a group's blend mode"));
            }
            one(LayerEdit::SetBlend(*m))
        }
        Op::Raise | Op::Lower | Op::Reorder(_) => Ok(match r.steps {
            Steps::None => Vec::new(),
            Steps::Up(n) => vec![LayerEdit::Raise; n],
            Steps::Down(n) => vec![LayerEdit::Lower; n],
        }),
        Op::Move(dx, dy) => one(LayerEdit::Offset { dx: *dx, dy: *dy }),
        Op::Channels(list) => {
            let at = edit::layer_index(file, r.lyid).map_err(refused)?;
            let rec = &file.layers()[at];
            pixels_apply(rec)?;
            let bps = sample_bytes(file.header.depth)
                .ok_or_else(|| refuse(PIXELS, format!("a {}-bit file", file.header.depth)))?;
            let mut out = Vec::new();
            for (id, samples) in list {
                let (w, h) = rec
                    .channel_rect(*id)
                    .size()
                    .map_err(|e| refuse(PIXELS, format!("channel {id}: {e}")))?;
                let want = w * h * bps;
                if samples.len() != want {
                    return Err(refuse(
                        PIXELS,
                        format!(
                            "channel {id}: {} bytes of samples; its {w}x{h} rectangle at {} \
                             bits needs {want}",
                            samples.len(),
                            file.header.depth
                        ),
                    ));
                }
                out.push(LayerEdit::ReplaceChannel {
                    channel: *id,
                    samples: samples.clone(),
                });
            }
            Ok(out)
        }
        Op::Interleaved { alpha, data } => {
            pixels_apply(&file.layers()[edit::layer_index(file, r.lyid).map_err(refused)?])?;
            if file.header.color_mode != ColorMode::Rgb || file.header.depth != 8 {
                return Err(refuse(
                    PIXELS,
                    "--rgb and --rgba take 8-bit RGB files; give each channel with --channel",
                ));
            }
            let at = edit::layer_index(file, r.lyid).map_err(refused)?;
            let rec = &file.layers()[at];
            let (w, h) = rec
                .rect
                .size()
                .map_err(|e| refuse(PIXELS, format!("the layer's rectangle: {e}")))?;
            let n = if *alpha { 4 } else { 3 };
            if data.len() != w * h * n {
                return Err(refuse(
                    PIXELS,
                    format!(
                        "{} bytes; the layer's {w}x{h} pixels need {}",
                        data.len(),
                        w * h * n
                    ),
                ));
            }
            let ids: &[i16] = if *alpha { &[0, 1, 2, -1] } else { &[0, 1, 2] };
            Ok(ids
                .iter()
                .enumerate()
                .map(|(k, id)| LayerEdit::ReplaceChannel {
                    channel: *id,
                    samples: data.iter().skip(k).step_by(n).copied().collect(),
                })
                .collect())
        }
    }
}

/// The planted fault `neighbour-touched`: the next layer's hidden flag flipped too.
fn plant_neighbour(file: &mut PsdFile, lyid: u32) {
    let Ok(t) = edit::layer_index(file, lyid) else {
        return;
    };
    let n = file.layers().len();
    let next = (t + 1..n)
        .chain(0..t)
        .find(|&j| file.layers()[j].section_type() != SectionType::BoundingDivider);
    if let Some(j) = next {
        let f = &mut file.layers_mut()[j].flags;
        let hidden = f.hidden();
        f.set_hidden(!hidden);
    }
}

/// What a call made of `bytes`: the written file, and what it read and wrote.
struct Output {
    bytes: Vec<u8>,
    effect: CallEffect,
}

/// Runs `verb` with `args` on `bytes`, whose index `view` is: the whole file read, edited and
/// written again.
fn output_of(
    bytes: &[u8],
    view: &IndexView,
    verb: Verb,
    args: &[String],
) -> Result<Output, BlobVerbRefused> {
    let call = parse(verb, args)?;
    let mut layout = Layout::of(view);
    let r = resolve(&mut layout, &call)?;
    // the planted fault: the first version this thread saw, edited again (two runs from one
    // base)
    let stale;
    let src: &[u8] = if mutant::active("parallel-runs") {
        stale = mutant::remember(bytes);
        &stale
    } else {
        bytes
    };
    let mut file = PsdFile::from_bytes(src)
        .map_err(|e| refuse(UNREADABLE, format!("the full reader refused the file: {e}")))?;
    for e in edits_of(&file, &call, &r)? {
        edit::apply(&mut file, r.lyid, &e).map_err(refused)?;
    }
    if matches!(call.op, Op::Visible(_)) && mutant::active("neighbour-touched") {
        plant_neighbour(&mut file, r.lyid);
    }
    let out = file
        .to_bytes()
        .map_err(|e| refuse(UNREADABLE, format!("the writer refused: {e}")))?;
    Ok(Output {
        bytes: out,
        effect: r.effect,
    })
}

/// The written file `argv` (a verb's words and its arguments) makes of `bytes`, whose index
/// `view` is: what the verb's plan, applied, gives. The pack's own test rows use it; a host
/// runs verbs through the kit ([`crate::command::run`]).
pub fn written(bytes: &[u8], view: &IndexView, argv: &[String]) -> Result<Vec<u8>, String> {
    let (verb, args) = Verb::split(argv).ok_or("not a layer verb")?;
    output_of(bytes, view, verb, args)
        .map(|o| o.bytes)
        .map_err(|e| format!("{e:?}"))
}

fn run_verb(
    ctx: &BlobVerbCtx<'_>,
    src: &mut dyn Read,
    args: &[String],
    verb: Verb,
) -> Result<BlobVerbOut, BlobVerbRefused> {
    let view = ctx
        .index()
        .ok_or_else(|| refuse(UNREADABLE, "the version has no layer index"))?;
    let mut bytes = Vec::new();
    src.read_to_end(&mut bytes)
        .map_err(|e| refuse(UNREADABLE, format!("the version can't be read: {e}")))?;
    let o = output_of(&bytes, view, verb, args)?;
    let e = o.effect;
    let plan = plan_of(&bytes, &o.bytes);
    let list = |s: &BTreeSet<String>| Value::List(s.iter().map(Value::from).collect());
    let data = Value::obj([
        ("verb", Value::from(verb.name())),
        ("layer", Value::from(e.target.as_str())),
        ("read", list(&e.reads)),
        ("wrote", list(&e.writes)),
        ("on", Value::from(ctx.version())),
    ]);
    let mut out = BlobVerbOut::edit(plan, format!("{} {}\n", verb.word(), e.target))
        .with_data(data)
        .viewing(e.target.clone());
    for k in &e.writes {
        out = out.touching(k.clone());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// base64: how `layer pixels` takes its samples
// ---------------------------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` as standard base64 with padding: how `layer pixels` takes samples.
pub fn base64(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                s.push(B64[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// Standard base64, padded or not; `None` for anything else.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let t = s.trim_end_matches('=');
    if s.len() - t.len() > 2 || t.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(t.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for b in t.bytes() {
        let v = B64.iter().position(|&x| x == b)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if acc != 0 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_every_length() {
        for n in 0..40usize {
            let b: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            let s = base64(&b);
            assert_eq!(s.len() % 4, 0, "{n}: padded");
            assert_eq!(base64_decode(&s).as_deref(), Some(&b[..]), "{n}");
            assert_eq!(
                base64_decode(s.trim_end_matches('=')).as_deref(),
                Some(&b[..]),
                "{n}: unpadded"
            );
        }
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64_decode("TW=u"), None, "padding inside");
        assert_eq!(base64_decode("T"), None, "a lone character");
        assert_eq!(base64_decode("TWF*"), None, "outside the alphabet");
        assert_eq!(base64_decode("TWF="), None, "nonzero trailing bits");
    }

    #[test]
    fn the_plan_is_the_one_differing_range() {
        let p = plan_of(b"abcdef", b"abXYdef");
        assert_eq!(p.spans.len(), 1);
        assert_eq!((p.spans[0].at, p.spans[0].len), (2, 1));
        assert_eq!(p.spans[0].with, b"XY");
        assert!(plan_of(b"same", b"same").is_empty());
        let p = plan_of(b"aaaa", b"aa");
        assert_eq!((p.spans[0].at, p.spans[0].len), (2, 2));
        assert!(p.spans[0].with.is_empty());
        let p = plan_of(b"aa", b"aaaa");
        assert_eq!((p.spans[0].at, p.spans[0].len), (2, 0));
        assert_eq!(p.spans[0].with, b"aa");
    }

    #[test]
    fn arguments_parse_or_refuse() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let ok = |v: Verb, args: &[&str]| parse(v, &a(args)).map(|c| c.op).ok();
        assert_eq!(ok(Verb::Hide, &["@lyid:3"]), Some(Op::Visible(false)));
        assert_eq!(ok(Verb::Unhide, &["3"]), Some(Op::Visible(true)));
        assert_eq!(ok(Verb::Hide, &["@lyid:3", "x"]), None);
        assert_eq!(
            ok(Verb::Opacity, &["@lyid:3", "50%"]),
            Some(Op::Opacity(128))
        );
        assert_eq!(
            ok(Verb::Opacity, &["@lyid:3", "255"]),
            Some(Op::Opacity(255))
        );
        assert_eq!(ok(Verb::Opacity, &["@lyid:3", "256"]), None);
        assert_eq!(ok(Verb::Opacity, &["@lyid:3", "101%"]), None);
        assert_eq!(
            ok(Verb::Blend, &["@lyid:3", "multiply"]),
            Some(Op::Blend(BlendMode::Multiply))
        );
        assert_eq!(
            ok(Verb::Blend, &["@lyid:3", "scrn"]),
            Some(Op::Blend(BlendMode::Screen))
        );
        assert_eq!(ok(Verb::Blend, &["@lyid:3", "zzzz"]), None);
        assert_eq!(
            ok(Verb::Rename, &["@lyid:3", "--", "--odd name"]),
            Some(Op::Rename("--odd name".into()))
        );
        assert_eq!(
            ok(Verb::Move, &["@lyid:3", "--by", "7,-5"]),
            Some(Op::Move(7, -5))
        );
        assert_eq!(ok(Verb::Move, &["@lyid:3", "--by", "7"]), None);
        assert_eq!(
            ok(Verb::Reorder, &["@lyid:3", "--above", "@lyid:4"]),
            Some(Op::Reorder(To::Above("@lyid:4".into())))
        );
        assert_eq!(ok(Verb::Reorder, &["@lyid:3", "--top", "--bottom"]), None);
        assert_eq!(
            ok(
                Verb::Pixels,
                &["@lyid:3", "--channel", "0", "--samples", "AAE="]
            ),
            Some(Op::Channels(vec![(0, vec![0, 1])]))
        );
        assert_eq!(ok(Verb::Pixels, &["@lyid:3", "--channel", "0"]), None);
        assert_eq!(
            ok(Verb::Pixels, &["@lyid:3", "--rgba", "AAAAAA=="]),
            Some(Op::Interleaved {
                alpha: true,
                data: vec![0, 0, 0, 0]
            })
        );
        assert_eq!(
            ok(
                Verb::Pixels,
                &["@lyid:3", "--rgb", "AAAA", "--rgba", "AAAA"]
            ),
            None
        );
    }

    #[test]
    fn verbs_split_from_argv() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let argv = a(&["layer", "hide", "@lyid:2"]);
        let (v, rest) = Verb::split(&argv).expect("a verb");
        assert_eq!((v, rest.len()), (Verb::Hide, 1));
        assert!(Verb::split(&a(&["layer", "list"])).is_none());
        for v in Verb::ALL {
            assert_eq!(Verb::of(v.name()), Some(v));
        }
        for (n, m) in BLEND_NAMES {
            assert_eq!(blend_of(n), Some(*m));
            assert_eq!(blend_name(*m), *n);
        }
    }
}

//! The live xlsx pack ([`XlsxLive`]): a workbook as a live keyed doc on the kit's structured
//! mode, so a person can watch an agent's verbs land in a grid.
//!
//! - [`model`]: the roots, keys and fields, and the workbook read into them ([`model::import`]);
//! - [`keyed`]: formulas with their references written as keys;
//! - [`doc`]: the live workbook as a verb reads it (positions from order and gaps) and the
//!   edits a verb builds;
//! - [`verbs`]: the agent's verbs, with bounded reads, the structure facet and the mix rule;
//! - [`view_schema`]: the kit's view index of a workbook (sheets and rows) and what the pack
//!   derives on it.
//!
//! **Keys:** a sheet's is its `sheetId` (`s<sheetId>`); rows and columns are minted (`s<sheetId>-
//! r<n>`, `s<sheetId>-c<n>`), as the read model mints them ([`crate::keys`]), and a verb mints
//! one past the higher of the book's mark and every key the store holds for that sheet, under
//! the session lock.
//!
//! - [`splice`]: the live content written back into the carrier with its pairing, and an
//!   outside save taken in.
//!
//! **Writing the file** ([`splice`]): the kit keeps the carrier (the file's bytes at the sync
//! point) and the pack's pairing with it (each row's and column's key and place), and
//! the pack splices the live content into the carrier ([`Pack::encode_from_paired`]): the
//! structural journal's inserts and deletes, then the cells that differ. Untouched is the
//! carrier, byte for byte. An outside save ([`Pack::reconcile`]) becomes the doc, keyed past
//! every key the store holds.

pub mod doc;
pub mod keyed;
pub mod model;
pub mod splice;
pub mod verbs;
pub mod view_schema;

use std::collections::{BTreeMap, HashSet};

use k2_mpc_base::doc::Neutral;
use k2_mpc_base::elem::{Anchor, Key, ListOp, MapOp, Value};
use k2_mpc_base::schema::{Kind, Schema};
use k2_mpc_base::session::{
    Declined, Pack, PackContent, PackError, Pairing, Reconciled, SpliceError, View,
};
use k2_mpc_base::view_index::{ViewIndex, ViewSchema, ViewSource};

pub use model::{
    import, parse_key, Ax, Import, KeyStats, Parsed, Reg, Struct, BOOK, CELLS, COLS, COL_PROPS,
    ROWS, SHEETS, SHEET_PROPS,
};

use crate::XlsxLimits;

/// The live schema. Its name is stamped on each stored doc.
pub const SCHEMA: Schema = Schema {
    name: "xlsx",
    roots: &[
        (SHEETS, Kind::MovableList),
        (SHEET_PROPS, Kind::Map),
        (ROWS, Kind::MovableList),
        (CELLS, Kind::Map),
        (COLS, Kind::MovableList),
        (COL_PROPS, Kind::Map),
        (BOOK, Kind::Map),
    ],
};

/// The composite map roots, with their lists.
pub const COMPOSITE: &[(&str, &str)] = &[(SHEET_PROPS, SHEETS), (CELLS, ROWS), (COL_PROPS, COLS)];

/// The codec settings a live workbook is stored with: a format byte.
pub const CODEC: &[u8] = &[1];

/// `s` cut to at most `max` bytes, on a character boundary.
pub(crate) fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

/// The live pack for `.xlsx`. It holds no file bytes: the kit keeps the carrier.
#[derive(Debug, Default)]
pub struct XlsxLive {
    pub limits: XlsxLimits,
}

impl XlsxLive {
    pub fn new(limits: XlsxLimits) -> Self {
        XlsxLive { limits }
    }
}

impl Pack for XlsxLive {
    fn schema(&self) -> Schema {
        SCHEMA
    }

    fn decode(&self, bytes: &[u8]) -> Result<PackContent, Declined> {
        Ok(PackContent {
            roots: import(bytes, &self.limits)?.content,
            codec: CODEC.to_vec(),
        })
    }

    /// A workbook is written only by splicing into its carrier ([`Pack::encode_from`]).
    fn encode(&self, content: &[(String, Neutral)], codec: &[u8]) -> Result<Vec<u8>, PackError> {
        let _ = (content, codec);
        Err(PackError(
            "a live workbook is written by splicing into its file's bytes, and none are kept \
             for this doc: open it from its file"
                .into(),
        ))
    }

    fn wants_carrier(&self) -> bool {
        true
    }

    /// The carrier back when the live content is what it decodes to; anything else needs the
    /// pairing ([`Pack::encode_from_paired`], which the kit calls for this pack).
    fn encode_from(
        &self,
        carrier: &[u8],
        content: &[(String, Neutral)],
        codec: &[u8],
    ) -> Result<Vec<u8>, PackError> {
        let _ = codec;
        let decoded = import(carrier, &self.limits)
            .map_err(|d| PackError(format!("the carrier doesn't read: {d}")))?;
        fn sorted(c: &[(String, Neutral)]) -> Vec<&(String, Neutral)> {
            let mut v: Vec<&(String, Neutral)> = c.iter().collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        }
        if sorted(&decoded.content) == sorted(content) {
            return Ok(carrier.to_vec());
        }
        Err(PackError(
            "a changed live workbook is written with its carrier's pairing: the file is left as \
             it was"
                .into(),
        ))
    }

    fn wants_pairing(&self) -> bool {
        true
    }

    /// Each row's and column's key and place, and each sheet's structure count
    /// ([`splice::pairing`]).
    fn pairing(&self, content: &[(String, Neutral)], codec: &[u8]) -> Result<Pairing, PackError> {
        let _ = codec;
        splice::pairing(content)
    }

    /// The live content spliced into the carrier ([`splice::encode_from_paired`]).
    fn encode_from_paired(
        &self,
        carrier: &[u8],
        pairing: &Pairing,
        content: &[(String, Neutral)],
        codec: &[u8],
    ) -> Result<Vec<u8>, SpliceError> {
        let _ = codec;
        splice::encode_from_paired(carrier, pairing, content, &self.limits)
    }

    /// An outside save as the doc ([`splice::reconcile`]).
    fn reconcile(&self, synced: &View, bytes: &[u8], codec: &[u8]) -> Result<Reconciled, Declined> {
        let _ = codec;
        splice::reconcile(synced, bytes, &self.limits)
    }

    fn view_schema(&self) -> Option<ViewSchema> {
        Some(view_schema::VIEW)
    }

    fn view_derive(&self, source: ViewSource<'_>, index: &mut ViewIndex) {
        view_schema::derive(source, index);
    }

    /// `@sheet:<sheetId>`, `@sheet:<sheetId>/row:r<n>`, `@sheet:<sheetId>/col:c<n>`.
    fn address_of(&self, root: &str, key: &Key) -> String {
        view_schema::address_of(root, key)
    }

    fn key_of(&self, root: &str, address: &str) -> Option<Key> {
        view_schema::key_of(root, address)
    }

    /// A row's or column's sheet by its key alone (`s3-r12` is on `s3`).
    fn container_of(&self, root: &str, key: &Key) -> Option<(String, Key)> {
        match (root, parse_key(key.as_str())?) {
            (ROWS | COLS, Parsed::Axis(sid, _, _)) | (SHEETS, Parsed::Sheet(sid)) => {
                Some((SHEETS.to_owned(), model::sheet_key(sid)))
            }
            _ => None,
        }
    }

    fn verbs(&self) -> &'static [k2_mpc_base::tools::PackVerb] {
        verbs::VERBS
    }

    fn composite(&self) -> &'static [(&'static str, &'static str)] {
        COMPOSITE
    }
}

/// The edits that make a list `old` (with its deleted elements `hidden`) into `new`, by key:
/// deletes, then inserts and restores (each placed after the element before it in `new`),
/// then the moves that put the order right, then value changes.
pub fn list_edits(
    old: &[(Key, Value)],
    hidden: Option<&BTreeMap<Key, Value>>,
    new: &[(Key, Value)],
) -> Vec<ListOp> {
    let mut ops = Vec::new();
    let new_keys: HashSet<&Key> = new.iter().map(|(k, _)| k).collect();
    let mut order: Vec<Key> = Vec::new();
    for (k, _) in old {
        if new_keys.contains(k) {
            order.push(k.clone());
        } else {
            ops.push(ListOp::Delete { key: k.clone() });
        }
    }
    let old_vals: BTreeMap<&Key, &Value> = old.iter().map(|(k, v)| (k, v)).collect();
    let mut prev: Option<Key> = None;
    for (k, v) in new {
        if !old_vals.contains_key(k) {
            let at = prev.clone().map_or(Anchor::Start, Anchor::After);
            if hidden.is_some_and(|h| h.contains_key(k)) {
                ops.push(ListOp::Restore { key: k.clone() });
                ops.push(ListOp::Move {
                    key: k.clone(),
                    to: at,
                });
                if hidden.and_then(|h| h.get(k)) != Some(v) {
                    ops.push(ListOp::Set {
                        key: k.clone(),
                        value: v.clone(),
                    });
                }
            } else {
                ops.push(ListOp::Insert {
                    key: k.clone(),
                    at,
                    value: v.clone(),
                });
            }
            let pos = match &prev {
                Some(p) => order.iter().position(|x| x == p).map_or(0, |i| i + 1),
                None => 0,
            };
            order.insert(pos, k.clone());
        }
        prev = Some(k.clone());
    }
    for (i, (k, _)) in new.iter().enumerate() {
        let want = if i == 0 { None } else { Some(&new[i - 1].0) };
        let at = order.iter().position(|x| x == k).expect("placed");
        let before = if at == 0 { None } else { Some(&order[at - 1]) };
        if before != want {
            let to = want.cloned().map_or(Anchor::Start, Anchor::After);
            order.remove(at);
            let pos = match want {
                Some(w) => order.iter().position(|x| x == w).map_or(0, |j| j + 1),
                None => 0,
            };
            order.insert(pos, k.clone());
            ops.push(ListOp::Move { key: k.clone(), to });
        }
    }
    for (k, v) in new {
        if let Some(o) = old_vals.get(k) {
            if *o != v {
                ops.push(ListOp::Set {
                    key: k.clone(),
                    value: v.clone(),
                });
            }
        }
    }
    ops
}

/// The edits that make a map `old` into `new`.
pub fn map_edits(old: &BTreeMap<String, Value>, new: &BTreeMap<String, Value>) -> Vec<MapOp> {
    let mut ops = Vec::new();
    for (k, v) in new {
        if old.get(k) != Some(v) {
            ops.push(MapOp::Set {
                key: k.clone(),
                value: v.clone(),
            });
        }
    }
    for k in old.keys().filter(|k| !new.contains_key(*k)) {
        ops.push(MapOp::Delete { key: k.clone() });
    }
    ops
}

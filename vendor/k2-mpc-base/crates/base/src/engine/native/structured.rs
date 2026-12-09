//! The native adapter's movable-list and map roots.
//!
//! **One module.** Every use the kit makes of the native engine's list and map surface (their
//! edits, the entries a change reports for them, the reads of their state and of each register's
//! holder, the refusals of their ops) is made here, and no other kit file names that surface:
//! the source guard row in `store/native_structured_tests.rs` fails if one does. The native
//! engine keeps that surface out of its documentation and may change it within its 0.0.x
//! releases; a change there is met in this one file.
//!
//! **Written against the native engine 0.0.5**, the kit's exact pin.
//!
//! Where the two engines differ, this module keeps the kit's contract (the Yrs adapter's
//! behaviour), as `docs/design/native-list-map.md` sets out: a dropped element reads as unknown,
//! the holders the kit doesn't report stay unreported, an op that writes nothing gets its entry
//! here, and the engine's op refusals become the kit's by their codes.

use std::collections::BTreeMap;

use kessel_crdt::api::ReadStructured as _;
use kessel_crdt::change::{Applied as NApplied, Change, Edit as NEdit};
use kessel_crdt::engine::Doc as NDoc;
use kessel_crdt::refusal::Refusal;
use kessel_crdt::schema::RootKind;
use kessel_crdt::structured::{
    Effect as NEffect, ElemState as NElemState, Existence, Facet as NFacet, Key as NKey,
    ListApplied as NListApplied, ListOp as NListOp, ListOpKind as NListOpKind,
    MapApplied as NMapApplied, MapOp as NMapOp, Place, Value as NValue, LEFT_CHAIN_CAP,
};
use kessel_crdt::EventId;

use super::{planted, AdapterPlant};
use crate::doc::{ClientId, DocError, Edit};
use crate::elem::{
    check_map_key, Anchor, Applied, Effect, ElemState, Facet, Key, ListApplied, ListOp, ListOpKind,
    MapApplied, MapOp, MapOpKind, OpRefusal, Value, WriteId,
};
use crate::schema::Kind;

/// How the adapter turns an engine refusal it doesn't map here into the kit's error.
pub(super) type ErrOf<'a> = &'a dyn Fn(Refusal) -> DocError;

fn malformed(what: impl std::fmt::Display) -> DocError {
    DocError::Malformed(format!("a native list or map root: {what}"))
}

// ---- schema ----

/// The engine's root kind for a kit list or map kind; `None` for every other kind.
pub(super) fn root_kind(kind: Kind) -> Option<RootKind> {
    match kind {
        Kind::MovableList => Some(RootKind::MovableList),
        Kind::Map => Some(RootKind::Map),
        _ => None,
    }
}

// ---- identities and values ----

/// A write's identity: on the native engine every write is its own event, named by its agent
/// and its sequence number, op index 0 ([`WriteId`]).
fn write_of(ev: EventId) -> WriteId {
    WriteId::new(ev.agent.get(), ev.seq.get(), 0)
}

fn key_out(k: &Key) -> Result<NKey, DocError> {
    NKey::new(k.as_str())
        .ok_or_else(|| malformed(format!("key {:?} breaks the key rule", k.as_str())))
}

fn key_in(k: &NKey) -> Result<Key, DocError> {
    Key::new(k.as_str()).map_err(|e| malformed(format!("key {:?}: {e}", k.as_str())))
}

fn value_out(v: &Value) -> NValue {
    match v {
        Value::Null => NValue::Null,
        Value::Str(s) => NValue::Str(s.clone()),
    }
}

fn value_in(v: &NValue) -> Result<Value, DocError> {
    match v {
        NValue::Null => Ok(Value::Null),
        NValue::Str(s) => Ok(Value::Str(s.clone())),
        other => Err(malformed(format!(
            "a value the kit has no kind for: {other:?}"
        ))),
    }
}

fn opt_value_in(v: &Option<NValue>) -> Result<Option<Value>, DocError> {
    v.as_ref().map(value_in).transpose()
}

fn place_out(a: &Anchor) -> Result<Place, DocError> {
    Ok(match a {
        Anchor::Start => Place::Start,
        Anchor::End => Place::End,
        Anchor::After(k) => Place::After(key_out(k)?),
        Anchor::Before(k) => Place::Before(key_out(k)?),
    })
}

fn facet_out(f: Facet) -> NFacet {
    match f {
        Facet::Value => NFacet::Value,
        Facet::Position => NFacet::Position,
        Facet::Existence => NFacet::Existence,
    }
}

// ---- edits ----

fn list_op_out(op: &ListOp) -> Result<NListOp, DocError> {
    Ok(match op {
        ListOp::Insert { key, at, value } => NListOp::Insert {
            key: key_out(key)?,
            at: place_out(at)?,
            value: value_out(value),
        },
        ListOp::Move { key, to } => NListOp::Move {
            key: key_out(key)?,
            to: place_out(to)?,
        },
        ListOp::Delete { key } => NListOp::Delete { key: key_out(key)? },
        ListOp::Restore { key } => NListOp::Restore { key: key_out(key)? },
        ListOp::Set { key, value } => NListOp::Set {
            key: key_out(key)?,
            value: value_out(value),
        },
        ListOp::Drop { key } => NListOp::Drop { key: key_out(key)? },
    })
}

fn map_op_out(op: &MapOp) -> NMapOp {
    match op {
        MapOp::Set { key, value } => NMapOp::Set {
            key: key.clone(),
            value: value_out(value),
        },
        MapOp::Delete { key } => NMapOp::Delete { key: key.clone() },
    }
}

/// A kit list or map edit as the engine's; `None` for a text edit (the adapter sends those).
pub(super) fn edit_out(e: &Edit) -> Result<Option<NEdit>, DocError> {
    Ok(Some(match e {
        Edit::Text { .. } => return Ok(None),
        Edit::List { root, ops } => NEdit::List {
            root: root.clone(),
            ops: ops.iter().map(list_op_out).collect::<Result<_, _>>()?,
        },
        Edit::Map { root, ops } => NEdit::Map {
            root: root.clone(),
            ops: ops.iter().map(map_op_out).collect(),
        },
    }))
}

// ---- refusals ----

fn op_count(e: &Edit) -> usize {
    match e {
        Edit::Text { .. } => 0,
        Edit::List { ops, .. } => ops.len(),
        Edit::Map { ops, .. } => ops.len(),
    }
}

/// The key an anchor names, if any.
fn anchor_key(a: &Anchor) -> Option<&Key> {
    match a {
        Anchor::After(k) | Anchor::Before(k) => Some(k),
        Anchor::Start | Anchor::End => None,
    }
}

/// Whether `key` is known on list `root` just before op `index` of `edit`: held before the change
/// (the engine rolled the refused change back, so its reads are the state before it), or
/// inserted by an op of the change before it on that root.
fn known_before(
    doc: &NDoc,
    sent: &[&Edit],
    edit: usize,
    index: usize,
    root: &str,
    key: &Key,
) -> bool {
    let held = key_out(key)
        .ok()
        .and_then(|k| doc.elem(root, &k).ok())
        .is_some_and(|s| !matches!(s, NElemState::Unknown));
    held || sent[..=edit].iter().enumerate().any(|(i, e)| match e {
        Edit::List { root: r, ops } if r == root => {
            let upto = if i == edit { index } else { ops.len() };
            ops[..upto]
                .iter()
                .any(|o| matches!(o, ListOp::Insert { key: k, .. } if k == key))
        }
        _ => false,
    })
}

/// The kit's refusal of a list or map op the engine refused, by the refusal's code; `None` for
/// any other refusal, and for a code the kit doesn't map (the adapter's own mapping keeps its
/// code). `sent` are the change's list and map edits in the order the engine took them. The
/// engine names the root and the op's index in its edit, not the edit: the edit is the first on
/// that root with an op at that index (the kit's own paths edit a root once per change).
pub(super) fn op_refusal(doc: &NDoc, r: &Refusal, sent: &[&Edit]) -> Option<DocError> {
    let Refusal::Op {
        root, index, code, ..
    } = r
    else {
        return None;
    };
    let (at, edit) = sent
        .iter()
        .enumerate()
        .find(|(_, e)| e.root() == root.as_str() && op_count(e) > *index)?;
    let key = |k: &Key| k.as_str().to_owned();
    let refusal = match *edit {
        Edit::List { ops, .. } => {
            let op = &ops[*index];
            let anchor = match op {
                ListOp::Insert { at, .. } => anchor_key(at),
                ListOp::Move { to, .. } => anchor_key(to),
                _ => None,
            };
            match (code.0, op, anchor) {
                // the target is resolved before the anchor, as the engine does
                ("MPCE-E861", ListOp::Insert { .. }, Some(a)) => OpRefusal::UnknownKey(key(a)),
                ("MPCE-E861", ListOp::Move { key: k, .. }, Some(a)) => {
                    if known_before(doc, sent, at, *index, root, k) {
                        OpRefusal::UnknownKey(key(a))
                    } else {
                        OpRefusal::UnknownKey(key(k))
                    }
                }
                ("MPCE-E861", op, _) => OpRefusal::UnknownKey(key(op.key())),
                // a dropped element reads as unknown (the kit's contract), as the target
                ("MPCE-E866", op, _) => OpRefusal::UnknownKey(key(op.key())),
                // and as an anchor
                ("MPCE-E862", _, Some(a)) => OpRefusal::UnknownKey(key(a)),
                ("MPCE-E860", op, _) => OpRefusal::KeyExists(key(op.key())),
                ("MPCE-E863", op, _) => OpRefusal::SelfAnchor(key(op.key())),
                ("MPCE-E864", op, _) => OpRefusal::NotDeleted(key(op.key())),
                // a re-based op's: the other writer's, never the author's mistake
                ("MPCE-E867", op, _) => OpRefusal::KeyReusedConcurrently(key(op.key())),
                ("MPCE-E868", _, Some(a)) => OpRefusal::AnchorRemovedConcurrently(key(a)),
                _ => return None,
            }
        }
        Edit::Map { ops, .. } => match code.0 {
            "MPCE-E865" => match check_map_key(ops[*index].key()) {
                Err(e) => OpRefusal::BadMapKey(e),
                // the two rules disagree: the engine's code stands
                Ok(()) => return None,
            },
            _ => return None,
        },
        Edit::Text { .. } => return None,
    };
    Some(DocError::Op {
        root: root.clone(),
        index: *index,
        refusal,
    })
}

/// Test builds only: a list or map op refusal as `(root, the op's index, code)`, as the engine
/// gave it.
#[cfg(test)]
pub(super) fn op_refusal_parts(r: &Refusal) -> Option<(String, usize, &'static str)> {
    match r {
        Refusal::Op {
            root, index, code, ..
        } => Some((root.clone(), *index, code.0)),
        _ => None,
    }
}

// ---- the applied entries ----

/// One engine entry of a change, in apply order.
#[derive(Clone, Copy)]
enum Entry<'a> {
    List(&'a str, &'a NListApplied),
    Map(&'a str, &'a NMapApplied),
}

fn entries(change: &Change) -> Vec<Entry<'_>> {
    let mut out = Vec::new();
    for a in &change.applied {
        match a {
            NApplied::List { root, ops } => out.extend(ops.iter().map(|o| Entry::List(root, o))),
            NApplied::Map { root, ops } => out.extend(ops.iter().map(|o| Entry::Map(root, o))),
            _ => {}
        }
    }
    out
}

/// Test builds only: each list and map entry of a change as the engine reports it, in apply
/// order: its key and its effect (`"visible"`, `"hidden"`, `"none, own write"` when its own
/// write holds the register, else `"none"`).
#[cfg(test)]
pub(super) fn effects_for_tests(change: &Change) -> Vec<(String, &'static str)> {
    let name = |effect: NEffect, write: EventId| match effect {
        NEffect::Visible => "visible",
        NEffect::Hidden => "hidden",
        NEffect::None { winner } if winner == write => "none, own write",
        _ => "none",
    };
    entries(change)
        .into_iter()
        .map(|e| match e {
            Entry::List(_, a) => (a.key.as_str().to_owned(), name(a.effect, a.write)),
            Entry::Map(_, a) => (a.key.clone(), name(a.effect, a.write)),
        })
        .collect()
}

/// Every list and map write of a change, by its sequence number, in apply order.
pub(super) fn write_seqs(change: &Change) -> Vec<u64> {
    entries(change)
        .iter()
        .map(|e| match e {
            Entry::List(_, a) => a.write.seq.get(),
            Entry::Map(_, a) => a.write.seq.get(),
        })
        .collect()
}

fn kind_in(k: NListOpKind) -> Result<ListOpKind, DocError> {
    Ok(match k {
        NListOpKind::Insert => ListOpKind::Insert,
        NListOpKind::Move => ListOpKind::Move,
        NListOpKind::Delete => ListOpKind::Delete,
        NListOpKind::Restore => ListOpKind::Restore,
        NListOpKind::Set => ListOpKind::Set,
        NListOpKind::Drop => ListOpKind::Drop,
        other => {
            return Err(malformed(format!(
                "an op kind the kit has none for: {other:?}"
            )))
        }
    })
}

/// The register an op of `kind` writes.
fn facet_of(kind: ListOpKind) -> Facet {
    match kind {
        ListOpKind::Insert | ListOpKind::Move => Facet::Position,
        ListOpKind::Set => Facet::Value,
        ListOpKind::Delete | ListOpKind::Restore | ListOpKind::Drop => Facet::Existence,
    }
}

/// A list entry's holder as the kit reports it (§3 of the design): none for the existence of a
/// live or dropped element, none for a value no write set since an insert that gave none.
fn list_holder(a: &NListApplied, facet: Facet, holder: EventId) -> Option<WriteId> {
    let hide = match facet {
        Facet::Existence => matches!(a.existence_after, Existence::Live | Existence::Dropped),
        Facet::Value => holder == a.elem && a.value_after == Some(NValue::Null),
        Facet::Position => a.existence_after == Existence::Dropped,
    };
    (!hide).then(|| write_of(holder))
}

fn list_entry(a: &NListApplied) -> Result<ListApplied, DocError> {
    let kind = kind_in(a.kind)?;
    let effect = match a.effect {
        NEffect::Visible => Effect::Visible,
        NEffect::Hidden => Effect::Hidden,
        // a move of a live element to where it is, or a set of the value it already has: the
        // engine wrote it (its write holds the register) but reports that nothing shows; the
        // kit reports every move and set as written, as on Yrs (§4 of the design)
        NEffect::None { winner }
            if winner == a.write && matches!(kind, ListOpKind::Move | ListOpKind::Set) =>
        {
            if a.index_after.is_some() {
                Effect::Visible
            } else {
                Effect::Hidden
            }
        }
        NEffect::None { winner } => Effect::None {
            winner: list_holder(a, facet_of(kind), winner),
        },
        other => {
            return Err(malformed(format!(
                "an effect the kit has none for: {other:?}"
            )))
        }
    };
    Ok(ListApplied {
        kind,
        key: key_in(&a.key)?,
        write: write_of(a.write),
        index_before: a.index_before,
        index_after: a.index_after,
        value_before: opt_value_in(&a.value_before)?,
        // a dropped element has no value after (the kit's contract: nothing shows)
        value_after: if kind == ListOpKind::Drop {
            None
        } else {
            opt_value_in(&a.value_after)?
        },
        effect,
    })
}

fn map_entry(a: &NMapApplied) -> Result<MapApplied, DocError> {
    let effect = match a.effect {
        NEffect::Visible => Effect::Visible,
        NEffect::Hidden => Effect::Hidden,
        // an absent key has no holder the kit reports
        NEffect::None { winner } => Effect::None {
            winner: a.after.as_ref().map(|_| write_of(winner)),
        },
        other => {
            return Err(malformed(format!(
                "an effect the kit has none for: {other:?}"
            )))
        }
    };
    Ok(MapApplied {
        kind: if a.set {
            MapOpKind::Set
        } else {
            MapOpKind::Delete
        },
        key: a.key.clone(),
        write: write_of(a.write),
        before: opt_value_in(&a.before)?,
        after: opt_value_in(&a.after)?,
        effect,
    })
}

fn same_kind(op: ListOpKind, a: NListOpKind) -> bool {
    kind_in(a).is_ok_and(|k| k == op)
}

/// One live index across a list entry, forward: the entry's element leaves its index before,
/// then takes its index after.
fn index_forward(c: usize, a: &NListApplied) -> usize {
    shift(c, a.index_before, a.index_after)
}

/// A live index `c` of another key across a list entry that took its key out at `before` and
/// put it in at `after` (either absent).
fn shift(c: usize, before: Option<usize>, after: Option<usize>) -> usize {
    let mut c = c;
    if before.is_some_and(|x| x < c) {
        c -= 1;
    }
    if after.is_some_and(|y| y <= c) {
        c = c.saturating_add(1);
    }
    c
}

/// [`index_forward`], undone.
fn index_back(c: usize, a: &NListApplied) -> usize {
    let mut c = c;
    if a.index_after.is_some_and(|y| y < c) {
        c -= 1;
    }
    if a.index_before.is_some_and(|x| x <= c) {
        c += 1;
    }
    c
}

/// What the entries say about one key of one list root around position `q` of the change's
/// entries: the last entry on it before `q`, the first at or after `q`, and the root's other
/// entries.
struct Around<'a> {
    flat: &'a [Entry<'a>],
    root: &'a str,
    key: &'a Key,
    q: usize,
}

impl<'a> Around<'a> {
    fn on_root(&self) -> impl DoubleEndedIterator<Item = (usize, &'a NListApplied)> + '_ {
        self.flat
            .iter()
            .enumerate()
            .filter_map(move |(p, e)| match e {
                Entry::List(r, a) if *r == self.root => Some((p, *a)),
                _ => None,
            })
    }

    fn mine(&self, a: &NListApplied) -> bool {
        a.key.as_str() == self.key.as_str()
    }

    fn last_before(&self) -> Option<(usize, &'a NListApplied)> {
        self.on_root()
            .rev()
            .find(|(p, a)| *p < self.q && self.mine(a))
    }

    fn first_after(&self) -> Option<(usize, &'a NListApplied)> {
        self.on_root().find(|(p, a)| *p >= self.q && self.mine(a))
    }

    /// The element's value at `q`.
    fn value(&self, doc: &NDoc, err: ErrOf) -> Result<Value, DocError> {
        let v = if let Some((_, a)) = self.last_before() {
            opt_value_in(&a.value_after)?
        } else if let Some((_, a)) = self.first_after() {
            opt_value_in(&a.value_before)?
        } else {
            let k = key_out(self.key)?;
            opt_value_in(&doc.elem_value(self.root, &k).map_err(err)?)?
        };
        Ok(v.unwrap_or_default())
    }

    /// The element's live index at `q`: from its last entry before `q` forward, else from its
    /// first entry after `q` back, else from its index now back across every entry from `q`.
    fn index(&self, doc: &NDoc, err: ErrOf) -> Result<Option<usize>, DocError> {
        if let Some((p0, a)) = self.last_before() {
            let mut c = a.index_after;
            for (_, b) in self.on_root().filter(|(p, _)| *p > p0 && *p < self.q) {
                c = c.map(|c| index_forward(c, b));
            }
            return Ok(c);
        }
        let (mut c, upto) = match self.first_after() {
            Some((p1, a)) => (a.index_before, p1),
            None => {
                let k = key_out(self.key)?;
                let now = match doc.elem(self.root, &k).map_err(err)? {
                    NElemState::Live(i) => Some(i),
                    _ => None,
                };
                (now, self.flat.len())
            }
        };
        for (_, b) in self
            .on_root()
            .filter(|(p, _)| *p >= self.q && *p < upto)
            .rev()
        {
            c = c.map(|c| index_back(c, b));
        }
        Ok(c)
    }

    /// The element's existence holder at `q`: its last existence write before `q`, else the
    /// holder before its first existence write at or after `q`, else the holder now.
    fn existence_holder(&self, doc: &NDoc, err: ErrOf) -> Result<Option<EventId>, DocError> {
        let existence = |a: &NListApplied| {
            matches!(
                a.kind,
                NListOpKind::Delete | NListOpKind::Restore | NListOpKind::Drop
            )
        };
        if let Some((_, a)) = self
            .on_root()
            .rev()
            .find(|(p, a)| *p < self.q && self.mine(a) && existence(a))
        {
            return Ok(Some(a.write));
        }
        if let Some((_, a)) = self
            .on_root()
            .find(|(p, a)| *p >= self.q && self.mine(a) && existence(a))
        {
            return Ok(a.holder_before);
        }
        doc.winner(self.root, self.key.as_str(), NFacet::Existence)
            .map_err(err)
    }
}

/// The entry of a list op that wrote nothing (a delete of a deleted element, a restore of a live
/// one), as the Yrs adapter reports it: at position `q` of the change's entries.
fn list_noop(
    doc: &NDoc,
    err: ErrOf,
    flat: &[Entry<'_>],
    q: usize,
    root: &str,
    op: &ListOp,
    write: WriteId,
) -> Result<ListApplied, DocError> {
    let key = op.key();
    let around = Around { flat, root, key, q };
    let v = around.value(doc, err)?;
    let (index, winner) = match op {
        ListOp::Delete { .. } => (None, around.existence_holder(doc, err)?.map(write_of)),
        ListOp::Restore { .. } => (around.index(doc, err)?, None),
        other => {
            return Err(malformed(format!(
                "a {:?} of {:?} wrote nothing",
                other.kind(),
                key.as_str()
            )))
        }
    };
    Ok(ListApplied {
        kind: op.kind(),
        key: key.clone(),
        write,
        index_before: index,
        index_after: index,
        value_before: Some(v.clone()),
        value_after: Some(v),
        effect: Effect::None { winner },
    })
}

/// The kit's applied entries of a change's list and map edits (`edits`, in the caller's order):
/// one per op, in op order. The engine reports the ops that wrote; each op that wrote nothing
/// takes its entry here, from the entries around it and the reads after the change (§4 of the
/// design). Such an op is never written, so its write names the change by `clock` (the agent's
/// next sequence number before it) and an op index from 1, which no write of the engine has.
pub(super) fn applied(
    doc: &NDoc,
    err: ErrOf,
    change: &Change,
    edits: &[&Edit],
    client: ClientId,
    clock: u64,
) -> Result<Vec<Applied>, DocError> {
    let flat = entries(change);
    let drop_noops = planted(AdapterPlant::NoOpEntriesDropped);
    let mut q = 0usize;
    let mut noops = 0u32;
    let mut noop_write = || {
        noops += 1;
        WriteId::new(client, clock, noops)
    };
    let mut out = Vec::with_capacity(edits.len());
    for e in edits {
        match e {
            Edit::List { root, ops } => {
                let mut got = Vec::with_capacity(ops.len());
                for op in ops {
                    let hit = match flat.get(q) {
                        Some(Entry::List(r, a))
                            if *r == root.as_str()
                                && a.key.as_str() == op.key().as_str()
                                && same_kind(op.kind(), a.kind) =>
                        {
                            Some(*a)
                        }
                        _ => None,
                    };
                    match hit {
                        Some(a) => {
                            got.push(list_entry(a)?);
                            q += 1;
                        }
                        None => {
                            let n = list_noop(doc, err, &flat, q, root, op, noop_write())?;
                            if !drop_noops {
                                got.push(n);
                            }
                        }
                    }
                }
                out.push(Applied::List {
                    root: root.clone(),
                    ops: got,
                });
            }
            Edit::Map { root, ops } => {
                let mut got = Vec::with_capacity(ops.len());
                for op in ops {
                    let hit = match flat.get(q) {
                        Some(Entry::Map(r, a))
                            if *r == root.as_str()
                                && a.key == op.key()
                                && a.set == matches!(op, MapOp::Set { .. }) =>
                        {
                            Some(*a)
                        }
                        _ => None,
                    };
                    match (hit, op) {
                        (Some(a), _) => {
                            got.push(map_entry(a)?);
                            q += 1;
                        }
                        // a delete of an absent key
                        (None, MapOp::Delete { key }) => {
                            let w = noop_write();
                            if !drop_noops {
                                got.push(MapApplied {
                                    kind: MapOpKind::Delete,
                                    key: key.clone(),
                                    write: w,
                                    before: None,
                                    after: None,
                                    effect: Effect::None { winner: None },
                                });
                            }
                        }
                        (None, op) => {
                            return Err(malformed(format!(
                                "a map {:?} of {:?} wrote nothing",
                                op.kind(),
                                op.key()
                            )))
                        }
                    }
                }
                out.push(Applied::Map {
                    root: root.clone(),
                    ops: got,
                });
            }
            Edit::Text { .. } => return Err(malformed("a text edit among the list and map edits")),
        }
    }
    if q != flat.len() {
        return Err(malformed(format!(
            "the change reported {} entries, its ops took {q}",
            flat.len()
        )));
    }
    Ok(out)
}

/// Each list key's live index and value after its last entry, by (root, key).
type LastOnList<'a> = BTreeMap<(&'a str, &'a str), (Option<usize>, Option<Value>)>;

/// Debug builds: the structured half of the adapter's check of a change (§5 of the design; the
/// writes' sequence numbers are the adapter's order check). Each list key's last entry, its index
/// carried across the later entries on its root, holds what the reads after the change give (its
/// live index and value), and each map key's last entry its value.
pub(super) fn check_entries(doc: &NDoc, err: ErrOf, applied: &[Applied]) -> Result<(), String> {
    if planted(AdapterPlant::CheckRunsSkipsStructured) {
        return Ok(());
    }
    // each list key's live index and value after its last entry, its index carried across the
    // root's later entries
    let mut lists: LastOnList = BTreeMap::new();
    let mut last_map: BTreeMap<(&str, &str), &MapApplied> = BTreeMap::new();
    for a in applied {
        match a {
            Applied::List { root, ops } => {
                for o in ops {
                    for ((r, k), (c, _)) in lists.iter_mut() {
                        if *r == root.as_str() && *k != o.key.as_str() {
                            *c = c.map(|c| shift(c, o.index_before, o.index_after));
                        }
                    }
                    lists.insert(
                        (root, o.key.as_str()),
                        (o.index_after, o.value_after.clone()),
                    );
                }
            }
            Applied::Map { root, ops } => {
                for o in ops {
                    last_map.insert((root, o.key.as_str()), o);
                }
            }
            Applied::Text { .. } => {}
        }
    }
    for ((root, key), (index_after, value_after)) in lists {
        let k = NKey::new(key).ok_or_else(|| format!("key {key:?}"))?;
        let index = match doc.elem(root, &k).map_err(|r| err(r).to_string())? {
            NElemState::Live(i) => Some(i),
            _ => None,
        };
        let value = doc
            .elem_value(root, &k)
            .map_err(|r| err(r).to_string())?
            .map(|v| value_in(&v).map_err(|e| e.to_string()))
            .transpose()?;
        if index_after != index || value_after != value {
            return Err(format!(
                "{root}/{key}: the entries say ({index_after:?}, {value_after:?}), the reads \
                 ({index:?}, {value:?})"
            ));
        }
    }
    for ((root, key), o) in last_map {
        let value = doc
            .map_get(root, key)
            .map_err(|r| err(r).to_string())?
            .map(|v| value_in(&v).map_err(|e| e.to_string()))
            .transpose()?;
        if o.after != value {
            return Err(format!(
                "{root}/{key}: the last entry says {:?}, the read {value:?}",
                o.after
            ));
        }
    }
    Ok(())
}

// ---- reads ----

pub(super) fn list(doc: &NDoc, root: &str, err: ErrOf) -> Result<Vec<(Key, Value)>, DocError> {
    doc.list(root)
        .map_err(err)?
        .iter()
        .map(|(k, v)| Ok((key_in(k)?, value_in(v)?)))
        .collect()
}

/// A key's state: a deleted element is `Deleted`, a dropped one `Unknown` (as on Yrs, which
/// forgets it).
pub(super) fn elem(doc: &NDoc, root: &str, key: &str, err: ErrOf) -> Result<ElemState, DocError> {
    let Some(k) = NKey::new(key) else {
        return Ok(ElemState::Unknown);
    };
    Ok(match doc.elem(root, &k).map_err(err)? {
        NElemState::Live(i) => ElemState::Live(i),
        NElemState::Hidden => ElemState::Deleted,
        NElemState::Dropped | NElemState::Unknown => ElemState::Unknown,
        other => {
            return Err(malformed(format!(
                "a state the kit has none for: {other:?}"
            )))
        }
    })
}

pub(super) fn elem_value(
    doc: &NDoc,
    root: &str,
    key: &str,
    err: ErrOf,
) -> Result<Option<Value>, DocError> {
    let Some(k) = NKey::new(key) else {
        return Ok(None);
    };
    opt_value_in(&doc.elem_value(root, &k).map_err(err)?)
}

pub(super) fn hidden(doc: &NDoc, root: &str, err: ErrOf) -> Result<BTreeMap<Key, Value>, DocError> {
    doc.hidden(root)
        .map_err(err)?
        .iter()
        .map(|(k, v)| Ok((key_in(k)?, value_in(v)?)))
        .collect()
}

pub(super) fn places(doc: &NDoc, root: &str, err: ErrOf) -> Result<Vec<Key>, DocError> {
    doc.places(root).map_err(err)?.iter().map(key_in).collect()
}

/// A key's left chain, at most `max`: the engine's (at most its cap), or for a longer one the
/// kit's rule read from the places. Empty for a key with no place (unknown or dropped).
pub(super) fn left_chain(
    doc: &NDoc,
    root: &str,
    key: &str,
    max: usize,
    err: ErrOf,
) -> Result<Vec<String>, DocError> {
    let Some(k) = NKey::new(key) else {
        return Ok(Vec::new());
    };
    if doc.elem_value(root, &k).map_err(err)?.is_none() {
        return Ok(Vec::new());
    }
    if max <= LEFT_CHAIN_CAP {
        let mut c: Vec<String> = doc
            .left_chain(root, &k)
            .map_err(err)?
            .iter()
            .map(|k| k.as_str().to_owned())
            .collect();
        c.truncate(max);
        return Ok(c);
    }
    let places = places(doc, root, err)?;
    let Some(at) = places.iter().position(|p| p.as_str() == key) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for p in places[..at].iter().rev() {
        out.push(p.as_str().to_owned());
        if matches!(elem(doc, root, p.as_str(), err)?, ElemState::Live(_)) || out.len() == max {
            break;
        }
    }
    Ok(out)
}

pub(super) fn map(doc: &NDoc, root: &str, err: ErrOf) -> Result<BTreeMap<String, Value>, DocError> {
    doc.map(root)
        .map_err(err)?
        .iter()
        .map(|(k, v)| Ok((k.clone(), value_in(v)?)))
        .collect()
}

pub(super) fn map_get(
    doc: &NDoc,
    root: &str,
    key: &str,
    err: ErrOf,
) -> Result<Option<Value>, DocError> {
    opt_value_in(&doc.map_get(root, key).map_err(err)?)
}

/// The write holding a register, as the kit reports it (§3 of the design): `None` for an
/// unknown or dropped element, the existence of a live element, a value no write set since an
/// insert that gave none, an absent map key, and every map facet but the value.
pub(super) fn winner(
    doc: &NDoc,
    kind: Kind,
    root: &str,
    key: &str,
    facet: Facet,
    err: ErrOf,
) -> Result<Option<WriteId>, DocError> {
    if kind == Kind::Map {
        if facet != Facet::Value || doc.map_get(root, key).map_err(err)?.is_none() {
            return Ok(None);
        }
        return Ok(doc
            .winner(root, key, NFacet::Value)
            .map_err(err)?
            .map(write_of));
    }
    let Some(k) = NKey::new(key) else {
        return Ok(None);
    };
    let state = doc.elem(root, &k).map_err(err)?;
    if matches!(state, NElemState::Unknown | NElemState::Dropped) {
        return Ok(None);
    }
    if facet == Facet::Existence
        && matches!(state, NElemState::Live(_))
        && !planted(AdapterPlant::WinnerUnmasked)
    {
        return Ok(None);
    }
    let Some(h) = doc.winner(root, key, facet_out(facet)).map_err(err)? else {
        return Ok(None);
    };
    if facet == Facet::Value
        && doc.elem_id(root, &k).map_err(err)? == Some(h)
        && doc.elem_value(root, &k).map_err(err)? == Some(NValue::Null)
    {
        return Ok(None);
    }
    Ok(Some(write_of(h)))
}

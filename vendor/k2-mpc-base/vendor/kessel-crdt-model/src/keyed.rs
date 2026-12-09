//! The keyed face: a document of named MovableList and Map roots, edited by
//! **caller keys**, with one causal history across its roots. It is the reference a host's
//! model column implements its structured capabilities with (replicas, keyed edits, list and
//! map readers, merged changes), and the engine's structured property tests compare against.
//!
//! Composition (as [`crate::mlist`] and [`crate::map`], from the same two layers that never see
//! each other): per list root, one FugueMax slot order (`kessel-crdt-order`) and, per element, the
//! grow-only set of its ops with a pure read (`kessel-crdt-reg`); per map key, the key register
//! (`kessel_crdt_reg::key`). What this module adds:
//! - **one graph for the whole document**: every op is one event with an `(agent, seq)` ID,
//!   parents (its maker's frontier) and a lamport time of 1 + the parents' maximum, whatever
//!   root the op is on. Ops of one edit are consecutive events of one agent, each on top of the
//!   previous one, so the LWW order `(lamport, agent)` is document-wide;
//! - **keys**: a list element's key travels in its insert; every later op names the element by
//!   its insert's ID. A key is never reused in a list: an insert of a key the list has ever held
//!   (live, deleted or dropped) is refused ([`Refusal::KeyExists`], the engine's E860). A
//!   dropped element is forgotten by the readers ([`ElemState::Unknown`]) but keeps its key;
//! - **concurrent inserts of one key**: replicas that insert the same key without seeing
//!   each other's insert all keep theirs. The highest insert by `(lamport, agent, seq)` holds
//!   the key (every reader and every later op by key sees it); the rest are **shadowed**: kept,
//!   with the ops that name them, and listed only by [`Replica::shadowed`]. The highest insert
//!   holds the key whatever its state (deleted or dropped included). An insert delivered with a
//!   same-key insert in its own past is malformed ([`DeliverError::DupKey`]): its maker would
//!   have refused it;
//! - **anchors**, lowered once, when the op is made, to a placement that travels in the op:
//!   `After(k)` is right after `k`'s current slot; `Before(k)` is right after the slot before
//!   `k`'s (tombstones included); `End` is after the last slot; `Start` is the start. A move
//!   leaves its old slot behind as a tombstone;
//! - **map deletes are writes**: a delete has an identity like a set, so the winner of a deleted
//!   key is that delete, and a later set brings the key back;
//! - **the applied stream** of every edit, delivery and sync, in the host's terms: per op, the
//!   live index and value before and after, and its effect (visible, hidden or none, with the
//!   facet's winner).
//!
//! Deliberately simple (whole-state reads per op, no caches). Std only. It shares no code with
//! any engine: it is the reference, the engine is compared against it.

use crate::text::Id;
use crate::tree::{Origin, SiblingRule, TreeError};
use kessel_crdt_order::{Placement, SlotOrder};
use kessel_crdt_reg::key::{read_key_with, KeyKind, KeyReg, KeyRule, KeyWrite};
use kessel_crdt_reg::{self as reg, Existence, Kind, Op as ROp, ReadRule, Reg, RegError, View};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

pub use kessel_crdt_reg::Facet;

/// A list key's most bytes (`[0-9a-z._-]`, at least one).
pub const MAX_LIST_KEY_LEN: usize = 24;
/// A map key's most bytes (no NUL).
pub const MAX_MAP_KEY_LEN: usize = 256;

/// A value: null or a string.
#[derive(Clone, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub enum Value {
    Null,
    Str(String),
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(s.to_string())
    }
}

/// What a root is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum RootKind {
    List,
    Map,
}

/// Where an insert or a move puts an element, by key (see the module doc for the lowering).
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum Anchor {
    Start,
    End,
    After(String),
    Before(String),
}

/// One op on a list root, by key. Ops of one edit apply in order, each against the state the
/// previous ones left.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ListOp {
    /// A new element; `key` must never have been in the list.
    Insert {
        key: String,
        at: Anchor,
        value: Value,
    },
    /// A position write; a move of a deleted element moves where it would come back.
    Move { key: String, to: Anchor },
    /// Hide the element; its value and place are kept.
    Delete { key: String },
    /// Show it again: it covers every delete of it this replica holds that no undel it holds
    /// covers yet.
    Restore { key: String },
    /// A value write.
    Set { key: String, value: Value },
    /// Remove a deleted element for good; refused for a live one.
    Drop { key: String },
}

impl ListOp {
    pub fn key(&self) -> &str {
        match self {
            ListOp::Insert { key, .. }
            | ListOp::Move { key, .. }
            | ListOp::Delete { key }
            | ListOp::Restore { key }
            | ListOp::Set { key, .. }
            | ListOp::Drop { key } => key,
        }
    }
}

/// One op on a map root.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MapOp {
    Set { key: String, value: Value },
    Delete { key: String },
}

impl MapOp {
    pub fn key(&self) -> &str {
        match self {
            MapOp::Set { key, .. } | MapOp::Delete { key } => key,
        }
    }
}

/// One edit: ops on one root. An edit call takes several, applied in order as one change.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Edit {
    List { root: String, ops: Vec<ListOp> },
    Map { root: String, ops: Vec<MapOp> },
}

/// Why an edit is refused. Nothing of the edit is applied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// the schema has no such root
    UnknownRoot(String),
    /// the root is of the other kind
    WrongKind(String),
    /// a key the list doesn't know (never inserted, or dropped), as the op's element or anchor
    UnknownKey(String),
    /// an insert of a key the list has held (live, deleted or dropped): keys are never reused
    KeyExists(String),
    /// a move anchored on the moved element itself
    SelfAnchor(String),
    /// a drop of a live element
    NotDeleted(String),
    /// a key outside the key rules
    BadKey(String),
}

/// What an event does (keys lowered to IDs; an insert carries its key).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Op {
    Insert {
        root: String,
        key: String,
        value: Value,
        place: Placement<Id>,
    },
    Move {
        root: String,
        elem: Id,
        place: Placement<Id>,
    },
    Set {
        root: String,
        elem: Id,
        value: Value,
    },
    Delete {
        root: String,
        elem: Id,
    },
    Undel {
        root: String,
        elem: Id,
    },
    Drop {
        root: String,
        elem: Id,
    },
    MapSet {
        root: String,
        key: String,
        value: Value,
    },
    MapDelete {
        root: String,
        key: String,
    },
}

impl Op {
    pub fn root(&self) -> &str {
        match self {
            Op::Insert { root, .. }
            | Op::Move { root, .. }
            | Op::Set { root, .. }
            | Op::Delete { root, .. }
            | Op::Undel { root, .. }
            | Op::Drop { root, .. }
            | Op::MapSet { root, .. }
            | Op::MapDelete { root, .. } => root,
        }
    }
}

/// One event of the document's graph.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Event {
    pub id: Id,
    pub parents: BTreeSet<Id>,
    pub lamport: u64,
    pub op: Op,
}

/// One change: the events of one edit call, oldest first.
pub type Change = Vec<Event>;

/// Why a delivery fails. Nothing of it is applied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DeliverError {
    /// a parent is not known here yet (causal delivery)
    MissingDeps,
    /// lamport is not 1 + the parents' maximum
    BadLamport,
    /// an event whose ID is known with different content
    Conflict,
    /// an op on a root the schema doesn't have, or of the other kind
    BadRoot,
    /// an op on an element this list doesn't know
    UnknownElem,
    DupKey,
    Order(TreeError),
    Reg(RegError),
}

impl From<TreeError> for DeliverError {
    fn from(e: TreeError) -> Self {
        DeliverError::Order(e)
    }
}
impl From<RegError> for DeliverError {
    fn from(e: RegError) -> Self {
        DeliverError::Reg(e)
    }
}

/// Where a list key is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ElemState {
    /// live, at this index of the live order
    Live(usize),
    /// deleted (restorable)
    Deleted,
    /// never inserted here, or dropped
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum ListOpKind {
    Insert,
    Move,
    Delete,
    Restore,
    Set,
    Drop,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum MapOpKind {
    Set,
    Delete,
}

/// What an op did to what readers see.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Effect {
    /// the live order, a live value, or the map key changed
    Visible,
    /// a move or set that wins its register on a deleted element: nothing shows until a restore
    Hidden,
    /// nothing changed; the facet's (or the map key's) winner after the op
    None { winner: Option<Id> },
}

/// One list op as applied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ListApplied {
    pub kind: ListOpKind,
    pub key: String,
    pub write: Id,
    pub index_before: Option<usize>,
    pub index_after: Option<usize>,
    /// the element's value register (shown or not); `None` only before its insert
    pub value_before: Option<Value>,
    pub value_after: Option<Value>,
    pub effect: Effect,
}

/// One map op as applied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MapApplied {
    pub kind: MapOpKind,
    pub key: String,
    pub write: Id,
    /// the key's value (`None`: absent)
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub effect: Effect,
}

/// One entry of the applied stream.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Applied {
    List { root: String, op: ListApplied },
    Map { root: String, op: MapApplied },
}

/// Which of a key's concurrent inserts holds it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum DupRule {
    /// the highest by `(lamport, agent, seq)`
    Correct,
    /// a mutant: the highest by `(agent, lamport, seq)`
    AgentFirst,
}

/// The rules a replica runs: anything but the defaults is a mutant, kept for teeth.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    pub sibling: SiblingRule,
    pub read: ReadRule,
    pub key: KeyRule,
    pub dup: DupRule,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            sibling: SiblingRule::FugueMax,
            read: ReadRule::Correct,
            key: KeyRule::Correct,
            dup: DupRule::Correct,
        }
    }
}

#[derive(Clone, Debug)]
struct ListRoot {
    order: SlotOrder<Id>,
    slot_elem: BTreeMap<Id, Id>,
    regs: BTreeMap<Id, Reg<Id, Value>>,
    /// per key, the insert that holds it
    key_elem: BTreeMap<String, Id>,
    /// every insert's key, shadowed ones included
    elem_key: BTreeMap<Id, String>,
    /// per key, every insert of it as `(lamport, id)`
    key_inserts: BTreeMap<String, BTreeSet<(u64, Id)>>,
    dup: DupRule,
}

impl ListRoot {
    fn new(rule: SiblingRule, dup: DupRule) -> ListRoot {
        ListRoot {
            order: SlotOrder::with_rule(rule),
            slot_elem: BTreeMap::new(),
            regs: BTreeMap::new(),
            key_elem: BTreeMap::new(),
            elem_key: BTreeMap::new(),
            key_inserts: BTreeMap::new(),
            dup,
        }
    }

    /// the insert of `key` that holds it, by the replica's [`DupRule`]
    fn holder(&self, key: &str) -> Option<Id> {
        let ins = self.key_inserts.get(key)?;
        let best = match self.dup {
            DupRule::Correct => ins.iter().max(),
            DupRule::AgentFirst => ins.iter().max_by_key(|(l, id)| (id.agent, *l, id.seq)),
        };
        best.map(|(_, id)| *id)
    }

    /// whether `elem` holds its key (false for a shadowed insert)
    fn holds(&self, elem: Id) -> bool {
        self.elem_key
            .get(&elem)
            .is_some_and(|k| self.key_elem.get(k) == Some(&elem))
    }

    fn read(&self, elem: Id, rule: ReadRule) -> Option<View<Id, Value>> {
        self.regs.get(&elem).and_then(|r| reg::read_with(r, rule))
    }

    /// the slots shown with existence `want`: each element that holds its key, at its winning
    /// slot
    fn shown(&self, rule: ReadRule, want: Existence) -> Vec<Id> {
        let reads: BTreeMap<Id, View<Id, Value>> = self
            .regs
            .keys()
            .filter_map(|e| self.read(*e, rule).map(|v| (*e, v)))
            .collect();
        self.order
            .visible(|s| {
                self.slot_elem
                    .get(&s)
                    .filter(|e| self.holds(**e))
                    .and_then(|e| reads.get(e))
                    .is_some_and(|v| v.pos == s && v.existence == want)
            })
            .into_iter()
            .map(|s| self.slot_elem[&s])
            .collect()
    }

    fn live(&self, rule: ReadRule) -> Vec<Id> {
        self.shown(rule, Existence::Live)
    }

    fn view(&self, rule: ReadRule) -> Vec<(String, Value)> {
        self.live(rule)
            .into_iter()
            .map(|e| {
                (
                    self.elem_key[&e].clone(),
                    self.read(e, rule).expect("live is known").value,
                )
            })
            .collect()
    }

    /// the element of `key`, unless never inserted or dropped
    fn known(&self, key: &str, rule: ReadRule) -> Option<Id> {
        let e = *self.key_elem.get(key)?;
        match self.read(e, rule) {
            Some(v) if v.existence != Existence::Dropped => Some(e),
            _ => None,
        }
    }

    fn winner(&self, elem: Id, facet: Facet, rule: ReadRule) -> Option<Id> {
        let v = self.read(elem, rule)?;
        Some(match facet {
            Facet::Value => v.value_write,
            Facet::Position => v.pos,
            Facet::Existence => v.existence_holder,
        })
    }
}

/// One map root: per key, the register of its writes.
type MapRoot = BTreeMap<String, KeyReg<Id, Value>>;

/// One replica of a keyed document.
#[derive(Clone, Debug)]
pub struct Replica {
    agent: u64,
    config: Config,
    schema: BTreeMap<String, RootKind>,
    events: BTreeMap<Id, Event>,
    /// delivery order (a causal order)
    log: Vec<Id>,
    frontier: BTreeSet<Id>,
    lists: BTreeMap<String, ListRoot>,
    maps: BTreeMap<String, MapRoot>,
    /// this replica's own changes, oldest first (one per edit that wrote something)
    own: Vec<Vec<Id>>,
}

fn list_key_ok(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_LIST_KEY_LEN
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b"._-".contains(&b))
}

fn map_key_ok(key: &str) -> bool {
    key.len() <= MAX_MAP_KEY_LEN && !key.contains('\0')
}

impl Replica {
    /// An empty replica editing as `agent`, with roots `schema` (name, kind).
    pub fn new(agent: u64, schema: &[(&str, RootKind)]) -> Replica {
        Replica::with_config(agent, schema, Config::default())
    }

    pub fn with_config(agent: u64, schema: &[(&str, RootKind)], config: Config) -> Replica {
        let mut r = Replica {
            agent,
            config,
            schema: BTreeMap::new(),
            events: BTreeMap::new(),
            log: Vec::new(),
            frontier: BTreeSet::new(),
            lists: BTreeMap::new(),
            maps: BTreeMap::new(),
            own: Vec::new(),
        };
        for (name, kind) in schema {
            r.schema.insert(name.to_string(), *kind);
            match kind {
                RootKind::List => {
                    r.lists
                        .insert(name.to_string(), ListRoot::new(config.sibling, config.dup));
                }
                RootKind::Map => {
                    r.maps.insert(name.to_string(), BTreeMap::new());
                }
            }
        }
        r
    }

    /// A replica editing as `agent` holding `seed`, applied by `seed_agent` the same way on
    /// every replica (replicas made separately with the same seed share it).
    pub fn seeded(
        agent: u64,
        schema: &[(&str, RootKind)],
        seed_agent: u64,
        seed: &[Edit],
    ) -> Result<Replica, Refusal> {
        let mut r = Replica::new(agent, schema);
        r.edit_as(seed_agent, seed)?;
        r.own.clear();
        Ok(r)
    }

    /// Whether an undel covers only the deletes no undel in its past covers yet: the rule of
    /// record, always but in a test build's cover-rule comparison arm.
    fn covers_uncovered_only(&self) -> bool {
        true
    }

    pub fn agent(&self) -> u64 {
        self.agent
    }

    pub fn config(&self) -> Config {
        self.config
    }

    /// What this replica has seen (its frontier).
    pub fn version(&self) -> BTreeSet<Id> {
        self.frontier.clone()
    }

    pub fn has(&self, id: Id) -> bool {
        self.events.contains_key(&id)
    }

    /// Every event, in delivery order.
    pub fn log(&self) -> Vec<Event> {
        self.log.iter().map(|id| self.events[id].clone()).collect()
    }

    /// This replica's own changes, oldest first.
    pub fn own_changes(&self) -> Vec<Change> {
        self.own
            .iter()
            .map(|c| c.iter().map(|id| self.events[id].clone()).collect())
            .collect()
    }

    /// A replica holding the same events, editing as the same agent: what a process holds
    /// after a restart (the model has no store; its state is its event set).
    pub fn reloaded(&self) -> Replica {
        let mut r = Replica::with_config(self.agent, &self.schema_list(), self.config);
        for id in &self.log {
            r.integrate(&self.events[id])
                .expect("a replica's own log replays");
        }
        r.own = self.own.clone();
        r
    }

    fn schema_list(&self) -> Vec<(&str, RootKind)> {
        self.schema.iter().map(|(n, k)| (n.as_str(), *k)).collect()
    }

    fn fresh_id(&self, agent: u64) -> Id {
        let next = self
            .events
            .range(Id::new(agent, 0)..=Id::new(agent, u64::MAX))
            .next_back()
            .map_or(0, |(id, _)| id.seq + 1);
        Id::new(agent, next)
    }

    fn lamport_of(&self, parents: &BTreeSet<Id>) -> Option<u64> {
        let mut m: Option<u64> = None;
        for p in parents {
            let l = self.events.get(p)?.lamport;
            m = Some(m.map_or(l, |x: u64| x.max(l)));
        }
        Some(m.map_or(0, |x| x + 1))
    }

    fn closure(&self, roots: &BTreeSet<Id>) -> BTreeSet<Id> {
        let mut c = BTreeSet::new();
        let mut stack: Vec<Id> = roots.iter().copied().collect();
        while let Some(id) = stack.pop() {
            if c.insert(id) {
                if let Some(e) = self.events.get(&id) {
                    stack.extend(e.parents.iter().copied());
                }
            }
        }
        c
    }

    // ---------------------------------------------------------------------------------------
    // Reads

    fn list_root(&self, root: &str) -> Option<&ListRoot> {
        self.lists.get(root)
    }

    /// The live elements of list `root`, in order, with their values.
    pub fn list(&self, root: &str) -> Vec<(String, Value)> {
        self.list_root(root)
            .map_or_else(Vec::new, |l| l.view(self.config.read))
    }

    /// The deleted (restorable) keys of list `root`, in slot order.
    pub fn hidden(&self, root: &str) -> Vec<String> {
        self.list_root(root).map_or_else(Vec::new, |l| {
            l.shown(self.config.read, Existence::Hidden)
                .into_iter()
                .map(|e| l.elem_key[&e].clone())
                .collect()
        })
    }

    /// Where `key` is in list `root`.
    pub fn elem(&self, root: &str, key: &str) -> ElemState {
        let Some(l) = self.list_root(root) else {
            return ElemState::Unknown;
        };
        let Some(e) = l.known(key, self.config.read) else {
            return ElemState::Unknown;
        };
        match l.live(self.config.read).iter().position(|&x| x == e) {
            Some(i) => ElemState::Live(i),
            None => ElemState::Deleted,
        }
    }

    /// The element's value register (shown or not), unless never inserted or dropped.
    pub fn elem_value(&self, root: &str, key: &str) -> Option<Value> {
        let l = self.list_root(root)?;
        let e = l.known(key, self.config.read)?;
        l.read(e, self.config.read).map(|v| v.value)
    }

    /// The write that holds `facet` of `key`'s element (`None`: never inserted).
    pub fn winner(&self, root: &str, key: &str, facet: Facet) -> Option<Id> {
        let l = self.list_root(root)?;
        let e = *l.key_elem.get(key)?;
        l.winner(e, facet, self.config.read)
    }

    /// The element's insert ID: the insert that holds the key (`None`: never inserted here).
    pub fn elem_id(&self, root: &str, key: &str) -> Option<Id> {
        self.list_root(root)?.key_elem.get(key).copied()
    }

    /// The inserts of `key` that a concurrent insert of the same key shadows, highest
    /// first by the replica's rule; empty when the key has one insert or none.
    pub fn shadowed(&self, root: &str, key: &str) -> Vec<Id> {
        let Some(l) = self.list_root(root) else {
            return Vec::new();
        };
        let Some(ins) = l.key_inserts.get(key) else {
            return Vec::new();
        };
        let mut out: Vec<(u64, Id)> = ins
            .iter()
            .copied()
            .filter(|(_, id)| !l.holds(*id))
            .collect();
        match l.dup {
            DupRule::Correct => out.sort_by_key(|x| Reverse(*x)),
            DupRule::AgentFirst => out.sort_by_key(|(lm, id)| Reverse((id.agent, *lm, id.seq))),
        }
        out.into_iter().map(|(_, id)| id).collect()
    }

    /// How many runs the current places of `keys` (in this order) take: a run continues
    /// while the next key's slot comes right after the previous one's in the slot order
    /// (tombstones included) and has the next seq of the same agent. `None` for a key never
    /// inserted.
    pub fn place_runs(&self, root: &str, keys: &[String]) -> Option<usize> {
        let l = self.list_root(root)?;
        let slots = l.order.slots();
        let at: BTreeMap<Id, usize> = slots.iter().enumerate().map(|(i, s)| (*s, i)).collect();
        let mut runs = 0;
        let mut prev: Option<Id> = None;
        for k in keys {
            let e = *l.key_elem.get(k)?;
            let s = l.winner(e, Facet::Position, self.config.read)?;
            let joined = prev
                .is_some_and(|p| s.agent == p.agent && s.seq == p.seq + 1 && at[&s] == at[&p] + 1);
            if !joined {
                runs += 1;
            }
            prev = Some(s);
        }
        Some(runs)
    }

    /// Map `root`'s live keys and values.
    pub fn map(&self, root: &str) -> BTreeMap<String, Value> {
        let Some(m) = self.maps.get(root) else {
            return BTreeMap::new();
        };
        m.iter()
            .filter_map(
                |(k, r)| match read_key_with(r, self.config.key).map(|w| &w.kind) {
                    Some(KeyKind::Set(v)) => Some((k.clone(), v.clone())),
                    _ => None,
                },
            )
            .collect()
    }

    /// One map key's value (`None`: absent).
    pub fn map_get(&self, root: &str, key: &str) -> Option<Value> {
        let r = self.maps.get(root)?.get(key)?;
        match read_key_with(r, self.config.key).map(|w| &w.kind) {
            Some(KeyKind::Set(v)) => Some(v.clone()),
            _ => None,
        }
    }

    /// The write that holds map `key` now, a delete included (`None`: never written).
    pub fn map_winner(&self, root: &str, key: &str) -> Option<Id> {
        let r = self.maps.get(root)?.get(key)?;
        read_key_with(r, self.config.key).map(|w| w.id)
    }

    // ---------------------------------------------------------------------------------------
    // Delivery

    /// Deliver one event. Ok(None) if it was already here; else what it did. Atomic.
    pub fn deliver(&mut self, e: &Event) -> Result<Option<Applied>, DeliverError> {
        let mut work = self.clone();
        let out = work.integrate(e)?;
        *self = work;
        Ok(out)
    }

    /// Deliver one change another replica made; what it did here. Atomic.
    pub fn deliver_change(&mut self, change: &[Event]) -> Result<Vec<Applied>, DeliverError> {
        let mut work = self.clone();
        let mut out = Vec::new();
        for e in change {
            out.extend(work.integrate(e)?);
        }
        *self = work;
        Ok(out)
    }

    /// Deliver everything `from` has that this replica lacks; what it did here.
    pub fn sync_from(&mut self, from: &Replica) -> Result<Vec<Applied>, DeliverError> {
        let missing: Vec<Event> = from
            .log
            .iter()
            .filter(|id| !self.has(**id))
            .map(|id| from.events[id].clone())
            .collect();
        self.deliver_change(&missing)
    }

    fn integrate(&mut self, e: &Event) -> Result<Option<Applied>, DeliverError> {
        if let Some(old) = self.events.get(&e.id) {
            return if old == e {
                Ok(None)
            } else {
                Err(DeliverError::Conflict)
            };
        }
        if !e.parents.iter().all(|p| self.events.contains_key(p)) {
            return Err(DeliverError::MissingDeps);
        }
        if self.lamport_of(&e.parents) != Some(e.lamport) {
            return Err(DeliverError::BadLamport);
        }
        let want = match e.op {
            Op::MapSet { .. } | Op::MapDelete { .. } => RootKind::Map,
            _ => RootKind::List,
        };
        if self.schema.get(e.op.root()) != Some(&want) {
            return Err(DeliverError::BadRoot);
        }
        let past = self.closure(&e.parents);
        let applied = match &e.op {
            Op::MapSet { root, key, .. } | Op::MapDelete { root, key } => {
                let before = self.map_get(root, key);
                let kind = match &e.op {
                    Op::MapSet { value, .. } => KeyKind::Set(value.clone()),
                    _ => KeyKind::Delete,
                };
                let w = KeyWrite {
                    id: e.id,
                    agent: e.id.agent,
                    lamport: e.lamport,
                    kind,
                    restores_write: None,
                };
                let m = self.maps.get_mut(root).expect("schema checked");
                m.entry(key.clone()).or_default().apply(w)?;
                let after = self.map_get(root, key);
                let effect = if before != after {
                    Effect::Visible
                } else {
                    Effect::None {
                        winner: self.map_winner(root, key),
                    }
                };
                let kind = match e.op {
                    Op::MapSet { .. } => MapOpKind::Set,
                    _ => MapOpKind::Delete,
                };
                Applied::Map {
                    root: root.clone(),
                    op: MapApplied {
                        kind,
                        key: key.clone(),
                        write: e.id,
                        before,
                        after,
                        effect,
                    },
                }
            }
            op => self.integrate_list(e, op, &past)?,
        };
        for p in &e.parents {
            self.frontier.remove(p);
        }
        self.frontier.insert(e.id);
        self.events.insert(e.id, e.clone());
        self.log.push(e.id);
        Ok(Some(applied))
    }

    fn integrate_list(
        &mut self,
        e: &Event,
        op: &Op,
        past: &BTreeSet<Id>,
    ) -> Result<Applied, DeliverError> {
        let rule = self.config.read;
        let uncovered_only = self.covers_uncovered_only();
        let root = op.root().to_string();
        let l = self.lists.get_mut(&root).expect("schema checked");
        let (elem, kind, rkind, place) = match op {
            Op::Insert {
                key, value, place, ..
            } => {
                // a concurrent insert of the key is kept; one in this insert's past is not
                let seen = l.key_inserts.get(key);
                if seen.is_some_and(|s| s.iter().any(|(_, id)| past.contains(id))) {
                    return Err(DeliverError::DupKey);
                }
                (
                    e.id,
                    ListOpKind::Insert,
                    Kind::Insert(value.clone()),
                    Some(place),
                )
            }
            Op::Move { elem, place, .. } => (*elem, ListOpKind::Move, Kind::Move, Some(place)),
            Op::Set { elem, value, .. } => (*elem, ListOpKind::Set, Kind::Set(value.clone()), None),
            Op::Delete { elem, .. } => (*elem, ListOpKind::Delete, Kind::Delete, None),
            Op::Undel { elem, .. } => (*elem, ListOpKind::Restore, Kind::Undel, None),
            Op::Drop { elem, .. } => (*elem, ListOpKind::Drop, Kind::Drop, None),
            Op::MapSet { .. } | Op::MapDelete { .. } => unreachable!("a list op"),
        };
        if kind != ListOpKind::Insert && !l.regs.contains_key(&elem) {
            return Err(DeliverError::UnknownElem);
        }
        let view_before = l.view(rule);
        let live_before = l.live(rule);
        let value_before = l.read(elem, rule).map(|v| v.value);
        let mut elem_past: BTreeSet<Id> = match l.regs.get(&elem) {
            Some(r) => past.iter().copied().filter(|x| r.contains(*x)).collect(),
            None => BTreeSet::new(),
        };
        // an undel covers the deletes in its past that no undel in its past covers yet:
        // an undel's covers are the deletes its `past` holds, so those are left out
        if matches!(op, Op::Undel { .. }) && uncovered_only {
            if let Some(r) = l.regs.get(&elem) {
                let covered: BTreeSet<Id> = elem_past
                    .iter()
                    .filter_map(|x| r.get(*x))
                    .filter(|u| u.kind == Kind::Undel)
                    .flat_map(|u| u.past.iter().copied())
                    .filter(|d| r.get(*d).is_some_and(|o| o.kind == Kind::Delete))
                    .collect();
                elem_past.retain(|x| !covered.contains(x));
            }
        }
        let rop = ROp {
            id: e.id,
            agent: e.id.agent,
            lamport: e.lamport,
            past: elem_past,
            kind: rkind,
            restores_write: None,
        };
        if let Some(p) = place {
            l.order.insert(e.id, p)?;
            l.slot_elem.insert(e.id, elem);
        }
        l.regs.entry(elem).or_default().apply(rop)?;
        let key = match op {
            Op::Insert { key, .. } => {
                l.key_inserts
                    .entry(key.clone())
                    .or_default()
                    .insert((e.lamport, elem));
                l.elem_key.insert(elem, key.clone());
                let holder = l.holder(key).expect("the key has an insert");
                l.key_elem.insert(key.clone(), holder);
                key.clone()
            }
            _ => l.elem_key[&elem].clone(),
        };
        let view_after = l.view(rule);
        let live_after = l.live(rule);
        let read_after = l.read(elem, rule);
        let facet = match kind {
            ListOpKind::Insert | ListOpKind::Move => Facet::Position,
            ListOpKind::Set => Facet::Value,
            _ => Facet::Existence,
        };
        let winner = l.winner(l.key_elem[&key], facet, rule);
        let hidden = read_after
            .as_ref()
            .is_some_and(|v| v.existence != Existence::Live);
        let effect = if view_before != view_after {
            Effect::Visible
        } else if hidden
            && matches!(kind, ListOpKind::Move | ListOpKind::Set)
            && winner == Some(e.id)
        {
            Effect::Hidden
        } else {
            Effect::None { winner }
        };
        Ok(Applied::List {
            root,
            op: ListApplied {
                kind,
                key,
                write: e.id,
                index_before: live_before.iter().position(|&x| x == elem),
                index_after: live_after.iter().position(|&x| x == elem),
                value_before,
                value_after: read_after.map(|v| v.value),
                effect,
            },
        })
    }

    // ---------------------------------------------------------------------------------------
    // Generation (by key, against the state the previous ops left)

    /// Apply `edits` as this replica's agent, as one change.
    pub fn edit(&mut self, edits: &[Edit]) -> Result<Vec<Applied>, Refusal> {
        self.edit_as(self.agent, edits)
    }

    /// Apply `edits` as `agent`, as one change: every op one event, each on top of the
    /// previous one. A refused op refuses the whole change (nothing applied).
    pub fn edit_as(&mut self, agent: u64, edits: &[Edit]) -> Result<Vec<Applied>, Refusal> {
        let mut work = self.clone();
        let mut out = Vec::new();
        let mut ids = Vec::new();
        for ed in edits {
            match ed {
                Edit::List { root, ops } => {
                    work.check_root(root, RootKind::List)?;
                    for op in ops {
                        let wop = work.lower_list(root, op)?;
                        if work.is_noop(&wop) {
                            continue;
                        }
                        let (id, a) = work.local(agent, wop);
                        ids.push(id);
                        out.push(a);
                    }
                }
                Edit::Map { root, ops } => {
                    work.check_root(root, RootKind::Map)?;
                    for op in ops {
                        if !map_key_ok(op.key()) {
                            return Err(Refusal::BadKey(op.key().to_string()));
                        }
                        let wop = match op {
                            MapOp::Set { key, value } => Op::MapSet {
                                root: root.clone(),
                                key: key.clone(),
                                value: value.clone(),
                            },
                            MapOp::Delete { key } => Op::MapDelete {
                                root: root.clone(),
                                key: key.clone(),
                            },
                        };
                        if work.is_noop(&wop) {
                            continue;
                        }
                        let (id, a) = work.local(agent, wop);
                        ids.push(id);
                        out.push(a);
                    }
                }
            }
        }
        if !ids.is_empty() {
            work.own.push(ids);
        }
        *self = work;
        Ok(out)
    }

    /// A no-op is not a write: a delete of a deleted
    /// element, a restore of a live one and a map delete of an absent key make no event (no id,
    /// no version move, nothing to merge) and are left out of the applied stream. Judged on the
    /// state the edit's earlier ops left.
    fn is_noop(&self, op: &Op) -> bool {
        let rule = self.config.read;
        let existence = |root: &str, elem: &Id| {
            self.lists
                .get(root)
                .and_then(|l| l.read(*elem, rule))
                .map(|v| v.existence)
        };
        match op {
            Op::Delete { root, elem } => existence(root, elem) == Some(Existence::Hidden),
            Op::Undel { root, elem } => existence(root, elem) == Some(Existence::Live),
            Op::MapDelete { root, key } => self.map_get(root, key).is_none(),
            _ => false,
        }
    }

    fn check_root(&self, root: &str, want: RootKind) -> Result<(), Refusal> {
        match self.schema.get(root) {
            None => Err(Refusal::UnknownRoot(root.to_string())),
            Some(k) if *k != want => Err(Refusal::WrongKind(root.to_string())),
            Some(_) => Ok(()),
        }
    }

    fn local(&mut self, agent: u64, op: Op) -> (Id, Applied) {
        let parents = self.frontier.clone();
        let e = Event {
            id: self.fresh_id(agent),
            lamport: self.lamport_of(&parents).expect("the frontier is known"),
            parents,
            op,
        };
        let a = self
            .integrate(&e)
            .expect("a lowered op integrates")
            .expect("a new event");
        (e.id, a)
    }

    fn placement(
        &self,
        l: &ListRoot,
        at: &Anchor,
        moving: Option<&str>,
    ) -> Result<Placement<Id>, Refusal> {
        let rule = self.config.read;
        let anchor_slot = |k: &str| -> Result<Id, Refusal> {
            if moving == Some(k) {
                return Err(Refusal::SelfAnchor(k.to_string()));
            }
            let e = l
                .known(k, rule)
                .ok_or_else(|| Refusal::UnknownKey(k.to_string()))?;
            Ok(l.winner(e, Facet::Position, rule)
                .expect("a known element has a slot"))
        };
        let slots = l.order.slots();
        let left = match at {
            Anchor::Start => Origin::Start,
            Anchor::End => slots.last().map_or(Origin::Start, |s| Origin::Elem(*s)),
            Anchor::After(k) => Origin::Elem(anchor_slot(k)?),
            Anchor::Before(k) => {
                let s = anchor_slot(k)?;
                let i = slots
                    .iter()
                    .position(|&x| x == s)
                    .expect("the slot is in the order");
                if i == 0 {
                    Origin::Start
                } else {
                    Origin::Elem(slots[i - 1])
                }
            }
        };
        Ok(l.order.place_after(left).expect("a known origin"))
    }

    fn lower_list(&self, root: &str, op: &ListOp) -> Result<Op, Refusal> {
        let rule = self.config.read;
        let l = &self.lists[root];
        let key = op.key();
        if !list_key_ok(key) {
            return Err(Refusal::BadKey(key.to_string()));
        }
        if let ListOp::Insert { key, at, value } = op {
            if l.key_elem.contains_key(key) {
                return Err(Refusal::KeyExists(key.clone()));
            }
            return Ok(Op::Insert {
                root: root.to_string(),
                key: key.clone(),
                value: value.clone(),
                place: self.placement(l, at, None)?,
            });
        }
        let elem = l
            .known(key, rule)
            .ok_or_else(|| Refusal::UnknownKey(key.to_string()))?;
        let root = root.to_string();
        Ok(match op {
            ListOp::Move { to, .. } => Op::Move {
                root,
                elem,
                place: self.placement(l, to, Some(key))?,
            },
            ListOp::Set { value, .. } => Op::Set {
                root,
                elem,
                value: value.clone(),
            },
            ListOp::Delete { .. } => Op::Delete { root, elem },
            ListOp::Restore { .. } => Op::Undel { root, elem },
            ListOp::Drop { .. } => {
                let live = l
                    .read(elem, rule)
                    .is_some_and(|v| v.existence == Existence::Live);
                if live {
                    return Err(Refusal::NotDeleted(key.to_string()));
                }
                Op::Drop { root, elem }
            }
            ListOp::Insert { .. } => unreachable!("handled above"),
        })
    }
}

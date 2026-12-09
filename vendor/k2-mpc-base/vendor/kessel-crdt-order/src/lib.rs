//! The order layer of the reference models: a FugueMax list of opaque slot IDs.
//!
//! Slot order and per-element registers are separate crates with no
//! dependency between them. This crate is the slot order. It never sees an element, a value,
//! a delete or a register write: a slot is inserted with its placement, and the visible order
//! is the slot order filtered by a `shown` predicate the caller passes in. Which slots are
//! shown is the composition's business (`kessel-crdt-model`'s `list`, `mlist`), decided from the
//! register layer (`kessel-crdt-reg`).
//!
//! Def. 4, Def. 6, Algorithm 1 and Lemma 5 refer to Weidner & Kleppmann, "The Art of the
//! Fugue" (arXiv 2305.00583v3).
//!
//! - [`tree`]: the Fugue tree (Algorithm 1) with FugueMax's right-sibling rule (Def. 6). It
//!   is the one tree implementation: `kessel-crdt-model` re-exports it as `kessel_crdt_model::tree` (text,
//!   the tree model and the enumerator cross-check use it there).
//! - [`SlotOrder`]: slots in that tree. Generation ([`SlotOrder::place_after`]) reads the
//!   creator's order to pick a placement, which travels with the op; integration
//!   ([`SlotOrder::insert`]) applies a placement. Neither reads anything but slots.
#![forbid(unsafe_code)]

pub mod collapsed;
pub mod tree;

use tree::{Origin, Parent, SiblingRule, Side, Tree, TreeError};

/// Where a new slot goes: what Algorithm 1 broadcasts (parent, side and, for FugueMax, the
/// right origin) plus the left origin (Def. 4 needs it, and so do the Quint models, which
/// integrate by origins).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Placement<K> {
    pub left: Origin<K>,
    pub right: Origin<K>,
    pub parent: Parent<K>,
    pub side: Side,
}

/// The slot order: every slot ever inserted (a slot is never removed), in FugueMax order.
#[derive(Clone, Debug)]
pub struct SlotOrder<K> {
    tree: Tree<K>,
}

impl<K: Copy + Ord> Default for SlotOrder<K> {
    fn default() -> Self {
        SlotOrder::new()
    }
}

impl<K: Copy + Ord> SlotOrder<K> {
    /// A FugueMax slot order.
    pub fn new() -> SlotOrder<K> {
        SlotOrder::with_rule(SiblingRule::FugueMax)
    }

    /// A slot order with an explicit right-sibling rule (`SiblingRule::Fugue` is a mutant).
    pub fn with_rule(rule: SiblingRule) -> SlotOrder<K> {
        SlotOrder {
            tree: Tree::new(rule),
        }
    }

    pub fn rule(&self) -> SiblingRule {
        self.tree.rule()
    }

    pub fn contains(&self, slot: K) -> bool {
        self.tree.contains(slot)
    }

    pub fn len(&self) -> usize {
        self.tree.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    /// Generation: the placement of a new slot just after `left` (`Origin::Start`, or a slot
    /// of this order).
    pub fn place_after(&self, left: Origin<K>) -> Result<Placement<K>, TreeError> {
        if let Origin::Elem(k) = left {
            if !self.tree.contains(k) {
                return Err(TreeError::MissingParent);
            }
        }
        let right = self.tree.next_after(left);
        let (parent, side) = self.tree.placement(left, right)?;
        Ok(Placement {
            left,
            right,
            parent,
            side,
        })
    }

    /// Integration: insert `slot` at placement `p`. Ok(false) if the slot is already here
    /// (idempotent).
    pub fn insert(&mut self, slot: K, p: &Placement<K>) -> Result<bool, TreeError> {
        self.tree.integrate(slot, p.parent, p.side, p.right)
    }

    /// Every slot in order, tombstones included.
    pub fn slots(&self) -> Vec<K> {
        self.tree.order()
    }

    /// The visible order: the slots for which `shown` holds, in slot order.
    pub fn visible(&self, mut shown: impl FnMut(K) -> bool) -> Vec<K> {
        self.tree
            .order()
            .into_iter()
            .filter(|&s| shown(s))
            .collect()
    }
}

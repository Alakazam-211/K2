//! - **Integration** of a node (parent, side, right origin): its siblings are the parent's
//!   resident children on that side (none below C can be one: [`super::tree::placement`]
//!   makes a new node the right child of its left origin only if that has no right child in
//!   its creator's tree, else the left child of the next node, which then has no left child,
//!   and a creator's tree contains C); it goes after the rightmost descendant of the sibling
//!   before it (resident: a node above C has no descendant in C), or right after its parent,
//!   or before the leftmost descendant of the next left sibling, or right before its parent.
//!   Def. 6 compares right origins by list position.
//! - **Admission** ([`Collapsed::admit`], r2.2): the base first (a base lacking part of C is
//!   [`Refuse::StaleBase`]: `E182` for a client, re-based; `E264` for a relay, resynced), then
//!   the exact rule C and the defence-in-depth rule A against forged placements, each forged
//!   shape with its own code (`E265` right, `E266` left).
//! - **Collapse** of the resident elements in C: each takes its bits (a child **in C** on that
//!   side), leaves its siblings' list and keeps its resident children in its own; a child
//!   collapsing sets its (collapsed) parent's bit on its side. Both bits are monotone.
//! - **A cut**: the list with, per element, either the bits or (parent, side, right origin);
//!   loading rebuilds the children lists from list order (siblings are in list order).
//!
//! It is the oracle step 4's engine code is checked against, and it is checked here, against
//! [`super::tree::Tree`] (the full FugueMax tree), by `pt_collapsed_equals_the_full_tree`.

use std::collections::BTreeMap;

use crate::tree::{placement, Origin, Parent, Side, TreeError};

/// An element: collapsed (with its two bits) or resident (with its placement).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elem<K> {
    /// Below C. `left_child`: it has a left child in the tree below C (r2.2 bit 0);
    /// `right_child`: it has a right child there (r2.2 bit 1, r2.1's `0x80`).
    Collapsed { left_child: bool, right_child: bool },
    Resident {
        parent: Parent<K>,
        side: Side,
        right_origin: Origin<K>,
    },
}

/// The check of the forged-placement admission that refused an op.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Check {
    /// Rule C (and A): a right child of a collapsed element whose right bit is set (`E265`).
    RightBit,
    /// Rule C: a right child of the root while anything is collapsed (`E265`).
    RootRight,
    /// Rule C: a left child of a collapsed element whose left origin is not the nearest
    /// collapsed element before it (or the start, with none) (`E266`).
    LeftOrigin,
    /// Rule C: a left child of a collapsed element whose nearest collapsed predecessor has no
    /// right child below C (`E266`).
    LeftOriginBit,
    /// Rule A, defence in depth: a left child of a collapsed element whose left bit is set
    /// (`E266`). Logically redundant given rule C: it never fires on what C admits.
    LeftBit,
    /// A left child of the end (malformed).
    LeftOfEnd,
}

impl Check {
    /// The refusal code the engine gives it.
    pub fn code(self) -> &'static str {
        match self {
            Check::RightBit | Check::RootRight => "MPCE-E265",
            Check::LeftOrigin | Check::LeftOriginBit | Check::LeftBit => "MPCE-E266",
            Check::LeftOfEnd => "malformed",
        }
    }
}

/// Why [`Collapsed::admit`] refused an op.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refuse {
    /// Its base lacks part of C (`E182` for a client, `E264` for a relay): never "forged".
    StaleBase,
    /// A forged placement.
    Forged(Check),
}

/// The collapsed list.
#[derive(Clone, Debug)]
pub struct Collapsed<K> {
    list: Vec<K>,
    elems: BTreeMap<K, Elem<K>>,
    /// Resident children per (parent, side), in sibling order (root as `None`).
    kids: BTreeMap<(Option<K>, bool), Vec<K>>,
    /// Planted (the "bit ignored" bug): generation reads no collapsed element's right bit.
    pub ignore_bit: bool,
    pub no_admission: bool,
    /// Planted: checks of the admission removed.
    pub skip: Vec<Check>,
    /// Planted: the forged-placement checks run before the base check (an honest client on a
    /// stale base could then be refused as forged).
    pub forged_first: bool,
}

fn key<K: Copy>(p: Parent<K>, side: Side) -> (Option<K>, bool) {
    (
        match p {
            Parent::Root => None,
            Parent::Node(k) => Some(k),
        },
        side == Side::Right,
    )
}

impl<K: Copy + Ord + std::fmt::Debug> Collapsed<K> {
    /// The empty list.
    pub fn new() -> Self {
        Collapsed {
            list: Vec::new(),
            elems: BTreeMap::new(),
            kids: BTreeMap::new(),
            ignore_bit: false,
            no_admission: false,
            skip: Vec::new(),
            forged_first: false,
        }
    }

    /// The list order, tombstones included.
    pub fn order(&self) -> &[K] {
        &self.list
    }

    pub fn contains(&self, k: K) -> bool {
        self.elems.contains_key(&k)
    }

    /// An element's state.
    pub fn elem(&self, k: K) -> Option<Elem<K>> {
        self.elems.get(&k).copied()
    }

    fn pos(&self, k: K) -> Option<usize> {
        self.list.iter().position(|x| *x == k)
    }

    pub fn has_right_children(&self, p: Parent<K>) -> bool {
        if self
            .kids
            .get(&key(p, Side::Right))
            .is_some_and(|v| !v.is_empty())
        {
            return true;
        }
        match p {
            Parent::Root => !self.list.is_empty(),
            Parent::Node(k) => self.right_bit(k) && !self.ignore_bit,
        }
    }

    /// A local insert between `left` and the next element: its placement (parent, side) and
    /// right origin, as Algorithm 1 lines 24-28.
    pub fn generate(&self, left: Origin<K>) -> Result<(Parent<K>, Side, Origin<K>), TreeError> {
        let right = match left {
            Origin::Start => self.list.first().copied().map_or(Origin::End, Origin::Elem),
            Origin::Elem(k) => self
                .pos(k)
                .and_then(|i| self.list.get(i + 1))
                .copied()
                .map_or(Origin::End, Origin::Elem),
            Origin::End => return Err(TreeError::BadPlacement),
        };
        let lp = match left {
            Origin::Elem(k) => Parent::Node(k),
            _ => Parent::Root,
        };
        let (parent, side) = placement(left, right, self.has_right_children(lp))?;
        Ok((parent, side, right))
    }

    /// Whether `k` is collapsed.
    pub fn is_collapsed(&self, k: K) -> bool {
        matches!(self.elems.get(&k), Some(Elem::Collapsed { .. }))
    }

    /// Whether anything is collapsed.
    pub fn any_collapsed(&self) -> bool {
        self.elems
            .values()
            .any(|e| matches!(e, Elem::Collapsed { .. }))
    }

    /// Collapsed `k`'s right bit: it has a right child below C.
    fn right_bit(&self, k: K) -> bool {
        matches!(
            self.elems.get(&k),
            Some(Elem::Collapsed {
                right_child: true,
                ..
            })
        )
    }

    /// Collapsed `k`'s left bit: it has a left child below C.
    fn left_bit(&self, k: K) -> bool {
        matches!(
            self.elems.get(&k),
            Some(Elem::Collapsed {
                left_child: true,
                ..
            })
        )
    }

    fn on(&self, c: Check) -> bool {
        !self.skip.contains(&c)
    }

    /// Admission of an op (left origin `left`, side, right origin `right`; the parent is `left`
    /// for a right child, `right` for a left child) whose creator's base holds C or not
    /// (`base_holds_c`). **The base first**: an honest client on a stale base is re-based
    /// (`E182`) or resynced (`E264`), never refused as forged. Then r2.2's admission against
    /// forged placements, in this order:
    ///
    /// - **Rule C, exact** (with the right bit alone; a placement it refuses is impossible for a
    ///   creator whose state holds C, and one it admits is integrated exactly as the full tree
    ///   would):
    ///   - **a right child of a collapsed `L`** (or of the root while anything is collapsed): `L`
    ///     must have no right child below C (its right bit clear; the root: nothing collapsed),
    ///     since an honest creator makes a right child only of a left origin with none. Its
    ///     siblings are then all resident, the same on every replica (`E265`);
    ///   - **a left child of a collapsed `R`**: the left origin must be the nearest collapsed
    ///     element before `R` in the list (or the start, with none before), and have a right
    ///     child below C (the root: `R` itself is collapsed, so it has). Then `R` is the
    ///     leftmost element below C of that right subtree, so `R` has no left child below C,
    ///     and its siblings are all resident. (A resident left origin can't precede a
    ///     collapsed `R` this way: `R` would be in its subtree.) (`E266`)
    ///   - a parent that is resident: its children are all resident; nothing below C is
    ///     involved.
    /// - **Rule A, defence in depth**: a right child of a collapsed element with its right bit
    ///   set (rule C's first case), and a left child of a collapsed element with its left bit
    ///   set (`E266`). The left-bit check is **logically redundant given rule C** (above: what
    ///   C admits has no left child below C); the property test counts it never firing on what C admits.
    ///   (Conversely, for convergence alone the left bit is enough for left children: a left
    ///   child of collapsed `R` is placed differently below C only when `R` has left siblings
    ///   there, i.e. a left child below C. Rule C's left clauses refuse more: everything no
    ///   honest creator makes. The planted property test shows each side alone keeps convergence and
    ///   removing both diverges; both stay.)
    pub fn admit(
        &self,
        base_holds_c: bool,
        left: Origin<K>,
        side: Side,
        right: Origin<K>,
    ) -> Result<(), Refuse> {
        if self.forged_first {
            self.forged(left, side, right).map_err(Refuse::Forged)?;
        }
        if !base_holds_c {
            return Err(Refuse::StaleBase);
        }
        self.forged(left, side, right).map_err(Refuse::Forged)
    }

    /// The forged-placement checks alone (rule C, then rule A).
    pub fn forged(&self, left: Origin<K>, side: Side, right: Origin<K>) -> Result<(), Check> {
        if self.no_admission {
            return Ok(());
        }
        match side {
            Side::Right => match left {
                Origin::Start if self.any_collapsed() && self.on(Check::RootRight) => {
                    Err(Check::RootRight)
                }
                Origin::Elem(l)
                    if self.is_collapsed(l) && self.right_bit(l) && self.on(Check::RightBit) =>
                {
                    Err(Check::RightBit)
                }
                _ => Ok(()),
            },
            Side::Left => match right {
                Origin::End => Err(Check::LeftOfEnd),
                Origin::Elem(r) if self.is_collapsed(r) => {
                    let Some(i) = self.pos(r) else {
                        return Err(Check::LeftOrigin);
                    };
                    let prev = self.list[..i]
                        .iter()
                        .rev()
                        .find(|k| self.is_collapsed(**k))
                        .copied();
                    // rule C: the left origin is the nearest collapsed element before R ...
                    let origin_ok = match (left, prev) {
                        (Origin::Start, None) => true,
                        (Origin::Elem(l), Some(p)) => l == p,
                        _ => false,
                    };
                    if !origin_ok && self.on(Check::LeftOrigin) {
                        return Err(Check::LeftOrigin);
                    }
                    // ... with a right child below C (the root has one: R is collapsed)
                    let bit_ok = match left {
                        Origin::Elem(l) => self.right_bit(l),
                        _ => true,
                    };
                    if !bit_ok && self.on(Check::LeftOriginBit) {
                        return Err(Check::LeftOriginBit);
                    }
                    // rule A (defence in depth, redundant given C): R has no left child below C
                    if self.left_bit(r) && self.on(Check::LeftBit) {
                        return Err(Check::LeftBit);
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
        }
    }

    fn ro_pos(&self, o: Origin<K>) -> Result<usize, TreeError> {
        match o {
            Origin::End => Ok(usize::MAX),
            Origin::Elem(k) => self.pos(k).ok_or(TreeError::MissingRightOrigin),
            Origin::Start => Err(TreeError::BadPlacement),
        }
    }

    fn resident_ro(&self, k: K) -> Result<Origin<K>, TreeError> {
        match self.elems.get(&k) {
            Some(Elem::Resident { right_origin, .. }) => Ok(*right_origin),
            _ => Err(TreeError::MissingParent),
        }
    }

    fn leftmost(&self, mut x: K) -> K {
        while let Some(&c) = self.kids.get(&(Some(x), false)).and_then(|v| v.first()) {
            x = c;
        }
        x
    }

    fn rightmost(&self, mut x: K) -> K {
        while let Some(&c) = self.kids.get(&(Some(x), true)).and_then(|v| v.last()) {
            x = c;
        }
        x
    }

    /// Integrate node `id` (Algorithm 1 lines 30-38 with Def. 6, by list position below C).
    /// `Ok(false)` if it is already here.
    pub fn integrate(
        &mut self,
        id: K,
        parent: Parent<K>,
        side: Side,
        right_origin: Origin<K>,
    ) -> Result<bool, TreeError> {
        if self.contains(id) {
            return Ok(false);
        }
        if let Parent::Node(p) = parent {
            if !self.contains(p) {
                return Err(TreeError::MissingParent);
            }
        }
        let sibs = self
            .kids
            .get(&key(parent, side))
            .cloned()
            .unwrap_or_default();
        let (i, at) = match side {
            Side::Left => {
                let p = match parent {
                    Parent::Node(p) => p,
                    Parent::Root => return Err(TreeError::BadPlacement),
                };
                let i = sibs.iter().position(|&s| id < s).unwrap_or(sibs.len());
                let before = match sibs.get(i) {
                    Some(&s) => self.leftmost(s),
                    None => p,
                };
                (i, self.pos(before).ok_or(TreeError::MissingParent)?)
            }
            Side::Right => {
                let ro = self.ro_pos(right_origin)?;
                let mut i = sibs.len();
                for (j, &s) in sibs.iter().enumerate() {
                    let rs = self.ro_pos(self.resident_ro(s)?)?;
                    if ro > rs || (ro == rs && id < s) {
                        i = j;
                        break;
                    }
                }
                let after = match i.checked_sub(1).and_then(|j| sibs.get(j)) {
                    Some(&prev) => Some(self.rightmost(prev)),
                    None => match parent {
                        Parent::Node(p) => Some(p),
                        Parent::Root => None,
                    },
                };
                let at = match after {
                    Some(a) => self.pos(a).ok_or(TreeError::MissingParent)? + 1,
                    None => 0,
                };
                (i, at)
            }
        };
        self.list.insert(at, id);
        self.elems.insert(
            id,
            Elem::Resident {
                parent,
                side,
                right_origin,
            },
        );
        self.kids
            .entry(key(parent, side))
            .or_default()
            .insert(i, id);
        Ok(true)
    }

    /// Collapse every resident element `in_c` says is in C (C is causally stable and
    /// down-closed: the caller's claim).
    pub fn collapse(&mut self, in_c: impl Fn(K) -> bool) {
        let ks: Vec<K> = self
            .elems
            .iter()
            .filter(|(k, e)| matches!(e, Elem::Resident { .. }) && in_c(**k))
            .map(|(k, _)| *k)
            .collect();
        // every child of a resident element is resident (a child has its parent in its past,
        // and C is down-closed), so its children are all listed under it; each bit says
        // whether one of them on that side is **in C** (collapsing in this batch): the tree
        // below C only, a resident child never sets it (else an honest right child of an element
        // whose concurrent resident child had set it would be misjudged). Taken before any of the
        // batch leaves its list
        let has = |kids: &BTreeMap<(Option<K>, bool), Vec<K>>, k: K, right: bool| {
            kids.get(&(Some(k), right))
                .is_some_and(|v| v.iter().any(|c| in_c(*c)))
        };
        let bits: Vec<(K, bool, bool)> = ks
            .iter()
            .map(|k| (*k, has(&self.kids, *k, false), has(&self.kids, *k, true)))
            .collect();
        let mut parents: Vec<(K, Side)> = Vec::new();
        for (k, left_child, right_child) in bits {
            let Some(Elem::Resident { parent, side, .. }) = self.elems.get(&k).copied() else {
                continue;
            };
            if let Some(v) = self.kids.get_mut(&key(parent, side)) {
                v.retain(|x| *x != k);
            }
            if let Parent::Node(p) = parent {
                parents.push((p, side));
            }
            self.elems.insert(
                k,
                Elem::Collapsed {
                    left_child,
                    right_child,
                },
            );
        }
        // a child that collapses now joins the tree below C: its parent (collapsed now or
        // before, as C is down-closed) has a child on that side there. The bits describe the
        // tree below the current C: a resident child never sets one, its collapse does
        for (p, side) in parents {
            if let Some(Elem::Collapsed {
                left_child,
                right_child,
            }) = self.elems.get_mut(&p)
            {
                match side {
                    Side::Left => *left_child = true,
                    Side::Right => *right_child = true,
                }
            }
        }
    }

    /// The cut: per element in list order, its state.
    pub fn cut(&self) -> Vec<(K, Elem<K>)> {
        self.list
            .iter()
            .filter_map(|k| self.elems.get(k).map(|e| (*k, *e)))
            .collect()
    }

    /// Load a cut: the children lists from list order (siblings are in list order).
    pub fn load(cut: &[(K, Elem<K>)]) -> Self {
        let mut c = Collapsed::new();
        for (k, e) in cut {
            c.list.push(*k);
            c.elems.insert(*k, *e);
            if let Elem::Resident { parent, side, .. } = e {
                c.kids.entry(key(*parent, *side)).or_default().push(*k);
            }
        }
        c
    }

    /// Carry the planted switches over to a reloaded list.
    fn planted_like(mut self, o: &Self) -> Self {
        self.ignore_bit = o.ignore_bit;
        self.no_admission = o.no_admission;
        self.skip = o.skip.clone();
        self.forged_first = o.forged_first;
        self
    }

    /// Cut and load again (the planted switches kept).
    pub fn reload(&self) -> Self {
        Collapsed::load(&self.cut()).planted_like(self)
    }
}

impl<K: Copy + Ord + std::fmt::Debug> Default for Collapsed<K> {
    fn default() -> Self {
        Self::new()
    }
}

//! The aligner: which item of one version is which item of the next, for one axis (a sheet's
//! rows, or its columns), with no ids to go by. The rules are the kit's grid aligner's
//! (`k2-mpc-base` `table::reconcile`), on an item's **signature** (its content in a form
//! independent of where it is) and its **parts** (its cells, for similarity):
//!
//! 1. **Unique anchors.** A signature held by exactly one old item and exactly one new item
//!    pairs them, wherever they are.
//! 2. **Kept order.** The longest run of anchors in their old relative order is *stable*; the
//!    other anchors **moved** (still paired). Stable anchors cut both versions into slots: the
//!    stretch between two consecutive stable anchors (or an end).
//! 3. **In each slot, in this order:** equal signatures pair in order; then, when the slot's
//!    unpaired old and new items are as many, they pair in order (edited in place: nothing
//!    else could be meant); then an old and a new item that are each other's **unique best
//!    match** by shared parts, sharing at least half of the larger one's parts, pair (edited
//!    and its neighbours inserted or deleted). A tie pairs nothing.
//! 4. Everything else is an insert (new) or a delete (old).
//!
//! **Equal items are reported, not trusted** ([`Aligned::ambiguous`]): when a signature is on
//! both sides and more than once on either, which of the equal items is which is a choice the
//! content can't make (two identical rows, one deleted: which?). The pairing above still makes
//! one, so every key stays defined, but each old item of such a signature is listed, and a
//! merge that would rest on one of them keeps both instead ([`crate::merge`]).
//!
//! The work is bounded (the similarity step looks at no more than [`SIMILAR_MAX`] candidate
//! pairs per slot) and a pure function of the input: the same versions give the same pairing
//! on every machine.

use std::collections::HashMap;

/// The most old × new candidate pairs the similarity step weighs in one slot; past it, the
/// slot's leftovers are inserts and deletes.
pub const SIMILAR_MAX: usize = 1 << 16;

/// One item of an axis.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    /// Its content, independent of its position.
    pub sig: Vec<u8>,
    /// Its parts (cells), sorted, for similarity.
    pub parts: Vec<u64>,
}

/// The longest strictly increasing subsequence of `seq`, as indices into `seq`.
pub fn lis(seq: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev = vec![usize::MAX; seq.len()];
    for (i, &v) in seq.iter().enumerate() {
        let at = tails.partition_point(|&t| seq[t] < v);
        if at > 0 {
            prev[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut cur = tails.last().copied().unwrap_or(usize::MAX);
    while cur != usize::MAX {
        out.push(cur);
        cur = prev[cur];
    }
    out.reverse();
    out
}

/// Shared parts of two sorted multisets.
fn shared(a: &[u64], b: &[u64]) -> usize {
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                n += 1;
                i += 1;
                j += 1;
            }
        }
    }
    n
}

/// What [`align`] found: for each new item, the old item it is (or `None`: inserted), and which
/// pairs are stable (kept their relative order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aligned {
    /// `pairs[new] = Some(old)`.
    pub pairs: Vec<Option<usize>>,
    /// (old, new) pairs in the longest kept order: anchors for positions between items.
    pub stable: Vec<(usize, usize)>,
    /// Old items whose identity is a choice among equals: their signature is on both sides
    /// and more than once on one of them. Increasing.
    pub ambiguous: Vec<usize>,
}

impl Aligned {
    /// For each old item, the new item it is.
    pub fn inverse(&self, old_len: usize) -> Vec<Option<usize>> {
        let mut inv = vec![None; old_len];
        for (n, o) in self.pairs.iter().enumerate() {
            if let Some(o) = o {
                inv[*o] = Some(n);
            }
        }
        inv
    }
}

/// Align `old` to `new` ([`crate::align`]: the rules).
pub fn align(old: &[Item], new: &[Item]) -> Aligned {
    let mut pairs: Vec<Option<usize>> = vec![None; new.len()];
    let mut taken = vec![false; old.len()];

    // 1. unique anchors
    let mut count: HashMap<&[u8], (usize, usize, usize, usize)> = HashMap::new();
    for (i, it) in old.iter().enumerate() {
        let e = count.entry(&it.sig).or_insert((0, 0, 0, 0));
        e.0 += 1;
        e.2 = i;
    }
    for (i, it) in new.iter().enumerate() {
        let e = count.entry(&it.sig).or_insert((0, 0, 0, 0));
        e.1 += 1;
        e.3 = i;
    }
    // equal items on both sides, more than one on a side: which is which is a choice
    let ambiguous: Vec<usize> = old
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let e = count[it.sig.as_slice()];
            e.1 > 0 && (e.0 > 1 || e.1 > 1)
        })
        .map(|(i, _)| i)
        .filter(|_| !crate::mutant::active("xlsx_guess_equal_rows"))
        .collect();
    let mut anchors: Vec<(usize, usize)> = count
        .values()
        .filter(|e| e.0 == 1 && e.1 == 1)
        .map(|e| (e.2, e.3))
        .collect();
    anchors.sort_unstable();
    for &(o, n) in &anchors {
        pairs[n] = Some(o);
        taken[o] = true;
    }

    // 2. the stable run
    let news: Vec<usize> = anchors.iter().map(|a| a.1).collect();
    let mut stable: Vec<(usize, usize)> = lis(&news).into_iter().map(|i| anchors[i]).collect();

    // 3. slots between stable anchors
    let mut from = (0usize, 0usize);
    let mut ends: Vec<((usize, usize), (usize, usize))> = Vec::new();
    for &(o, n) in &stable {
        ends.push((from, (o, n)));
        from = (o + 1, n + 1);
    }
    ends.push((from, (old.len(), new.len())));
    let mut extra_stable = Vec::new();
    for ((o0, n0), (o1, n1)) in ends {
        let mut os: Vec<usize> = (o0..o1.max(o0)).filter(|&o| !taken[o]).collect();
        let mut ns: Vec<usize> = (n0..n1.max(n0)).filter(|&n| pairs[n].is_none()).collect();
        // equal signatures, in order
        let mut i = 0;
        let mut kept_n = Vec::new();
        for &n in &ns {
            while i < os.len() && taken[os[i]] {
                i += 1;
            }
            if let Some(k) = os[i..]
                .iter()
                .position(|&o| !taken[o] && old[o].sig == new[n].sig)
            {
                let o = os[i + k];
                pairs[n] = Some(o);
                taken[o] = true;
                extra_stable.push((o, n));
                i += k + 1;
            } else {
                kept_n.push(n);
            }
        }
        ns = kept_n;
        os.retain(|&o| !taken[o]);
        // as many on both sides: in order
        if os.len() == ns.len() {
            for (&o, &n) in os.iter().zip(&ns) {
                pairs[n] = Some(o);
                taken[o] = true;
                extra_stable.push((o, n));
            }
            continue;
        }
        if os.is_empty()
            || ns.is_empty()
            || os.len() * ns.len() > SIMILAR_MAX
            || crate::mutant::active("xlsx_no_similarity")
        {
            continue;
        }
        // unique best matches by shared parts
        let score = |o: usize, n: usize| -> usize {
            let s = shared(&old[o].parts, &new[n].parts);
            let big = old[o].parts.len().max(new[n].parts.len());
            if s > 0 && 2 * s >= big {
                s
            } else {
                0
            }
        };
        let best = |cands: &[usize], f: &dyn Fn(usize) -> usize| -> Option<usize> {
            let mut top = 0;
            let mut who = None;
            let mut tie = false;
            for &c in cands {
                let s = f(c);
                if s > top {
                    top = s;
                    who = Some(c);
                    tie = false;
                } else if s == top && s > 0 {
                    tie = true;
                }
            }
            if tie {
                None
            } else {
                who
            }
        };
        for &n in &ns {
            let Some(o) = best(&os, &|o| score(o, n)) else {
                continue;
            };
            if best(&ns, &|m| score(o, m)) == Some(n) && !taken[o] {
                pairs[n] = Some(o);
                taken[o] = true;
            }
        }
    }
    stable.extend(extra_stable);
    stable.sort_unstable();
    // only pairs that keep the order count as positions' anchors
    let seq: Vec<usize> = stable.iter().map(|p| p.1).collect();
    let keep = lis(&seq);
    let stable = keep.into_iter().map(|i| stable[i]).collect();
    Aligned {
        pairs,
        stable,
        ambiguous,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(s: &str) -> Item {
        let mut parts: Vec<u64> = s.bytes().map(u64::from).collect();
        parts.sort_unstable();
        Item {
            sig: s.as_bytes().to_vec(),
            parts,
        }
    }

    fn run(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
        let o: Vec<Item> = old.iter().map(|s| it(s)).collect();
        let n: Vec<Item> = new.iter().map(|s| it(s)).collect();
        align(&o, &n).pairs
    }

    #[test]
    fn lis_is_longest_and_increasing() {
        assert_eq!(lis(&[3, 1, 2, 5, 4, 6]), [1, 2, 4, 5]);
        assert_eq!(lis(&[]), Vec::<usize>::new());
        assert_eq!(lis(&[5, 4, 3]).len(), 1);
    }

    #[test]
    fn inserts_deletes_moves_and_edits() {
        // insert in the middle
        assert_eq!(
            run(&["a", "b", "c"], &["a", "x", "b", "c"]),
            [Some(0), None, Some(1), Some(2)]
        );
        // delete
        assert_eq!(run(&["a", "b", "c"], &["a", "c"]), [Some(0), Some(2)]);
        // a sort
        assert_eq!(
            run(&["c", "a", "b"], &["a", "b", "c"]),
            [Some(1), Some(2), Some(0)]
        );
        // an edit in place
        assert_eq!(
            run(&["a", "b", "c"], &["a", "B", "c"]),
            [Some(0), Some(1), Some(2)]
        );
        // an edit beside an insert: paired by what it shares
        assert_eq!(
            run(&["aa", "bbbb1", "cc"], &["aa", "zz", "bbbb2", "cc"]),
            [Some(0), None, Some(1), Some(2)]
        );
        // duplicates pair in order
        assert_eq!(
            run(&["d", "d", "e"], &["d", "d", "d", "e"]),
            [Some(0), Some(1), None, Some(2)]
        );
    }

    #[test]
    fn equal_items_are_ambiguous() {
        let amb = |old: &[&str], new: &[&str]| {
            let o: Vec<Item> = old.iter().map(|s| it(s)).collect();
            let n: Vec<Item> = new.iter().map(|s| it(s)).collect();
            align(&o, &n).ambiguous
        };
        // one of two equal rows deleted: which, the content can't say
        assert_eq!(amb(&["a", "x", "x", "b"], &["a", "x", "b"]), [1, 2]);
        // an equal row inserted
        assert_eq!(amb(&["a", "x", "b"], &["a", "x", "x", "b"]), [1]);
        // equal rows kept as they were: still a choice
        assert_eq!(amb(&["x", "x"], &["x", "x"]), [0, 1]);
        // equal rows all gone, or unique ones: no choice
        assert!(amb(&["x", "x", "b"], &["b"]).is_empty());
        assert!(amb(&["a", "b"], &["b", "a"]).is_empty());
    }

    #[test]
    fn a_tie_pairs_nothing() {
        // two equally good old matches for the edited row
        let p = run(&["q", "ab1", "ab2", "r"], &["q", "ab3", "r"]);
        assert_eq!(p, [Some(0), None, Some(3)]);
    }
}

//! Keys: what names a sheet, a row and a column across versions, where a position can't.
//!
//! An xlsx file has no row or column identity: a row is `r="5"`, a cell `r="B5"`, and a row
//! inserted above renumbers everything below it. So the model gives each sheet, row and column
//! a **key**, and positions stay inside one version's model.
//!
//! **Sheet keys** are native: `s<sheetId>`. The format requires `sheetId` to be unique in a
//! workbook (a repeated one is refused), and keeps it when a sheet is renamed or moved; the
//! name and the part (`sheet3.xml`) are not identities.
//!
//! **Row and column keys** are minted: `r<n>` and `c<n>`, per sheet, from counters that only
//! go up ([`Axis::next`]). Keys are never positions: `r3` is the third row this sheet's model
//! has keyed, whatever its number. A key, once minted in a sheet, is never minted again in that
//! sheet, even after its row is deleted, so an old key can never name a new row.
//!
//! **Which positions get a key.** A sheet has up to 1,048,576 rows and 16,384 columns, and a
//! file writes only the rows that hold something. The model keys only positions something in
//! the workbook stands on:
//! - every row the sheet writes (a `row` element), and every column a cell is in;
//! - every endpoint of a merged range, a table's range and a column format (`col` `min` and
//!   `max`), and every cell a drawing object is anchored on ([`crate::drawing`]), a comment is on, or its note's box is
//!   anchored on ([`crate::notes`]), and the rows (columns) on each side of a page break
//!   ([`crate::pagebreak`]);
//! - every endpoint of every reference into this sheet, from any sheet's formulas and from the
//!   defined names (three-dimensional and external references are not keyed: they keep their
//!   A1 text).
//!
//! So every reference a formula holds can be written as keys (row key and column key per
//! corner, plus its `$` flags), which is what a row insert must leave alone: a later release
//! renders references back to A1 from keys, and a range grows when a row is inserted inside
//! it because its corners are keys, not numbers.
//!
//! **Minting and carrying.** A first read ([`crate::read()`]) mints keys in position order: rows
//! top to bottom, columns left to right, `r1`, `r2`... A later read of the next version (the
//! merge) carries keys instead: it aligns the new version's rows to the version before by each
//! row's content ([`crate::model::Row::normal_form`]: values, R1C1 formulas and style IDs, so an
//! insert above leaves a row's form unchanged), gives a paired row the old key, and mints a new
//! key from the counter for a row that pairs with nothing. A pairing that
//! isn't unique is not made. The counters travel with the keys, so a carried axis never
//! re-mints a key it retired.

use std::fmt;

/// A sheet's key: `s<sheetId>`.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SheetKey(pub(crate) String);

impl SheetKey {
    /// The key of the sheet with this `sheetId`.
    pub fn of_sheet_id(id: u32) -> SheetKey {
        SheetKey(format!("s{id}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SheetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A row's or column's key within its sheet: `r<n>` or `c<n>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AxisKey(pub(crate) String);

impl AxisKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AxisKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One axis of a sheet (its rows, or its columns): the keyed positions in order, and the
/// counter keys are minted from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Axis {
    /// `r` for rows, `c` for columns.
    prefix: char,
    /// (position from 1, key), positions strictly increasing.
    entries: Vec<(u32, AxisKey)>,
    /// The next number to mint.
    next: u64,
}

impl Axis {
    /// An axis with keys minted for `positions` (any order, repeats ignored), in position
    /// order from 1.
    pub(crate) fn mint(prefix: char, mut positions: Vec<u32>) -> Axis {
        positions.sort_unstable();
        positions.dedup();
        let entries: Vec<(u32, AxisKey)> = positions
            .into_iter()
            .enumerate()
            .map(|(i, p)| (p, AxisKey(format!("{prefix}{}", i + 1))))
            .collect();
        let next = entries.len() as u64 + 1;
        Axis {
            prefix,
            entries,
            next,
        }
    }

    /// An axis from explicit (position, key) entries, sorted by position with no position or
    /// key twice, and its counter (above every key it ever minted).
    pub(crate) fn from_entries(prefix: char, entries: Vec<(u32, AxisKey)>, next: u64) -> Axis {
        debug_assert!(entries.windows(2).all(|w| w[0].0 < w[1].0));
        Axis {
            prefix,
            entries,
            next,
        }
    }

    /// A new key from the counter `next`, which moves past it.
    pub(crate) fn mint_next(prefix: char, next: &mut u64) -> AxisKey {
        let k = AxisKey(format!("{prefix}{next}"));
        *next += 1;
        k
    }

    /// The key at a position, if it has one.
    pub fn key_at(&self, position: u32) -> Option<&AxisKey> {
        self.entries
            .binary_search_by_key(&position, |e| e.0)
            .ok()
            .map(|i| &self.entries[i].1)
    }

    /// The position a key is at, if it is in this axis.
    pub fn position_of(&self, key: &AxisKey) -> Option<u32> {
        self.entries.iter().find(|e| &e.1 == key).map(|e| e.0)
    }

    /// The keyed positions and their keys, in order.
    pub fn entries(&self) -> &[(u32, AxisKey)] {
        &self.entries
    }

    /// How many positions have keys.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The next number this axis mints (`r<next>`): above every key it ever minted.
    pub fn next(&self) -> u64 {
        self.next
    }

    /// `r` or `c`.
    pub fn prefix(&self) -> char {
        self.prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_minted_in_position_order_and_never_are_positions() {
        let a = Axis::mint('r', vec![40, 3, 7, 3, 1_048_576]);
        let keys: Vec<(u32, &str)> = a.entries().iter().map(|(p, k)| (*p, k.as_str())).collect();
        assert_eq!(keys, [(3, "r1"), (7, "r2"), (40, "r3"), (1_048_576, "r4")]);
        assert_eq!(a.key_at(7).map(AxisKey::as_str), Some("r2"));
        assert_eq!(a.key_at(8), None);
        assert_eq!(a.position_of(&AxisKey("r3".into())), Some(40));
        assert_eq!(a.next(), 5);
        assert_eq!(Axis::mint('c', vec![]).next(), 1);
    }
}
